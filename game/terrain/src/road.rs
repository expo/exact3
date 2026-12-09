//! Shared analytical road & prairie elevation law (`P11`) used identically by
//! Rust mesh generation, prop grounding, `exact-game-terrain`, and `exact-game-foliage`.

use exact_game_core::math::{cos, exp, sin};

/// Analytical country-road and undulating prairie elevation parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoadProfile {
    /// Half-width of the dirt roadbed in metres (e.g. `2.7` -> `5.4` m wide road).
    pub road_half_width: f32,
    /// Width of the soft grass/weed verge flanking each side of the road (metres).
    pub verge_width: f32,
    /// Distance of left and right tire ruts from the road centreline (metres).
    pub rut_offset: f32,
    /// Half-width of each depressed tire track (metres).
    pub rut_width: f32,
    /// Depth of the recessed twin tire ruts (metres).
    pub rut_depth: f32,
    /// Gentle prairie hill amplitude outside the road corridor (metres).
    pub hill_amp: f32,
    /// Spatial frequency of prairie undulations (`1/m`).
    pub hill_freq: f32,
    /// Gentle sinusoidal lateral meander amplitude of the road (metres; `0.0` straight).
    pub road_curve: f32,
}

impl Default for RoadProfile {
    fn default() -> Self {
        Self {
            road_half_width: 2.8,
            verge_width: 1.6,
            rut_offset: 1.05,
            rut_width: 0.48,
            rut_depth: 0.065,
            hill_amp: 0.42,
            hill_freq: 0.022,
            road_curve: 0.0,
        }
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl RoadProfile {
    /// Validates road parameters fail-closed.
    pub fn validate(&self) -> Result<(), String> {
        let vals = [
            self.road_half_width,
            self.verge_width,
            self.rut_offset,
            self.rut_width,
            self.rut_depth,
            self.hill_amp,
            self.hill_freq,
            self.road_curve,
        ];
        if vals.iter().any(|v| !v.is_finite()) {
            return Err("RoadProfile contains non-finite values".into());
        }
        if self.road_half_width <= 0.0 || self.verge_width < 0.0 || self.rut_width <= 0.0 {
            return Err("RoadProfile requires positive road_half_width/rut_width and non-negative verge_width".into());
        }
        Ok(())
    }

    /// Road centreline X at world coordinate Z.
    pub fn center_x(&self, z: f32) -> f32 {
        self.road_curve * sin(z * 0.015)
    }

    /// Analytical ground elevation `y(x, z)` matching [`ROAD_PROFILE_WGSL`] within `1e-4 m`.
    pub fn elevation(&self, x: f32, z: f32) -> f32 {
        let dx = (x - self.center_x(z)).abs();
        let road_blend = smoothstep(
            self.road_half_width * 0.85,
            self.road_half_width + self.verge_width + 3.5,
            dx,
        );
        let hf = self.hill_freq;
        let hills = self.hill_amp
            * (sin(x * hf + 0.4) * cos(z * hf * 0.85 - 0.3)
                + 0.45 * sin((x * 0.7 - z * 0.6) * hf * 1.9))
            * road_blend;
        let in_road =
            1.0 - smoothstep(self.road_half_width * 0.88, self.road_half_width + 0.45, dx);
        let crown = 0.045 * (1.0 - smoothstep(0.0, self.road_half_width, dx));
        let rut_d = (dx - self.rut_offset).abs();
        let rw = self.rut_width.max(0.05);
        let rut = -self.rut_depth * exp(-(rut_d * rut_d) / (rw * rw)) * in_road;
        hills + crown + rut
    }

    /// Packs `RoadProfile` into two `vec4f` uniforms matching [`ROAD_PROFILE_WGSL`].
    pub fn packed(&self) -> [[f32; 4]; 2] {
        [
            [
                self.road_half_width,
                self.verge_width,
                self.rut_offset,
                self.rut_width.max(0.05),
            ],
            [
                self.rut_depth,
                self.hill_amp,
                self.hill_freq,
                self.road_curve,
            ],
        ]
    }
}

/// Pure WGSL road centreline and elevation helper matching [`RoadProfile::elevation`] (`P11`).
#[cfg(exact_baked_shaders)]
pub const ROAD_PROFILE_WGSL: &str = "";

/// Pure WGSL road centreline and elevation helper matching [`RoadProfile::elevation`] (`P11`).
#[cfg(not(exact_baked_shaders))]
pub const ROAD_PROFILE_WGSL: &str = r#"
fn exact_road_center_x(z: f32, r1: vec4f) -> f32 {
    return r1.w * sin(z * 0.015);
}

fn exact_road_elevation(x: f32, z: f32, r0: vec4f, r1: vec4f) -> f32 {
    let half_w = r0.x;
    let verge_w = r0.y;
    let rut_off = r0.z;
    let rw = max(r0.w, 0.05);
    let rut_depth = r1.x;
    let hill_amp = r1.y;
    let hf = r1.z;

    let dx = abs(x - exact_road_center_x(z, r1));
    let road_blend = smoothstep(half_w * 0.85, half_w + verge_w + 3.5, dx);
    let hills = hill_amp
        * (sin(x * hf + 0.4) * cos(z * hf * 0.85 - 0.3)
            + 0.45 * sin((x * 0.7 - z * 0.6) * hf * 1.9))
        * road_blend;
    let in_road = 1.0 - smoothstep(half_w * 0.88, half_w + 0.45, dx);
    let crown = 0.045 * (1.0 - smoothstep(0.0, half_w, dx));
    let rut_d = abs(dx - rut_off);
    let rut = -rut_depth * exp(-(rut_d * rut_d) / (rw * rw)) * in_road;
    return hills + crown + rut;
}
"#;
