use exact_game_core::components;
use exact_game_derive::Data;
use exact_game_math::{sin_cos, sqrt};
use exact_game_post::{Effect, ParameterKind, Parameters, SnippetField};

#[inline]
fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp_f32((x - edge0) / (edge1 - edge0), 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if len2 <= 1e-12 {
        return [0.0, 0.5, -0.8660254];
    }
    let inv = 1.0 / sqrt(len2);
    [v[0] * inv, v[1] * inv, v[2] * inv]
}

/// Depth-coupled procedural Rayleigh/Mie sky, exponential height fog with aerial
/// perspective, an optional lit cumulus layer, and 32-tap jittered volumetric sun
/// shafts for linear HDR views.
///
/// The sky is laid under what the lit pass left uncovered: a view posting this
/// effect leaves its sky open (`Solids::leave_sky`), so that panes, particles
/// and soft edges drawn against the sky keep their cover over the painted sky.
///
/// All parameters pack cleanly into the 8 `vec4f` `Effect` payload slots so
/// transitions across ticks and time-of-day presets blend smoothly.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct AtmosphericFog {
    /// `[dir.x, dir.y, dir.z, sun_intensity]` (`sun_dir` points toward the sun).
    pub sun: [f32; 4],
    /// `[r, g, b, disc_radius_rad]` (linear solar colour and angular disc radius).
    pub sun_colour: [f32; 4],
    /// `[r, g, b, fog_density]` (linear zenith luminance and base extinction 1/m).
    pub zenith_fog: [f32; 4],
    /// `[r, g, b, fog_height]` (linear horizon luminance and base height m).
    pub horizon_fog: [f32; 4],
    /// `[r, g, b, fog_falloff]` (linear ground luminance and height falloff 1/m).
    pub ground_fog: [f32; 4],
    /// `[shaft_intensity, shaft_decay, mie_g, fog_max_opacity]`.
    pub shafts: [f32; 4],
    /// `[sunset_warmth, star_intensity, aerial_scale, horizon_power]`.
    pub scatter: [f32; 4],
    /// `[time_of_day, cloud_cover, cloud_scale, cloud_drift]`. Time of day is
    /// `0.0..=1.0` (or a phase for star twinkle). The clouds are a lit cumulus layer
    /// (§2): cover `0` draws none, scale is how many cells span a sightline one unit
    /// above the horizon, and drift slides the layer downwind, advanced by the caller.
    pub clock: [f32; 4],
}

impl Default for AtmosphericFog {
    fn default() -> Self {
        Self::golden_dusk()
    }
}

impl AtmosphericFog {
    /// Warm magic-hour sunset (`~10 deg` elevation) with luminous shafts and valley mist.
    pub fn golden_dusk() -> Self {
        let d = normalize3([-0.42, 0.175, -0.89]);
        Self {
            sun: [d[0], d[1], d[2], 2.8],
            sun_colour: [1.0, 0.62, 0.28, 0.024],
            zenith_fog: [0.09, 0.14, 0.34, 0.0085],
            horizon_fog: [0.88, 0.44, 0.22, 1.5],
            ground_fog: [0.08, 0.06, 0.05, 0.085],
            shafts: [0.65, 0.93, 0.78, 0.92],
            scatter: [1.15, 0.0, 1.1, 0.52],
            clock: [0.78, 0.0, 0.0, 0.0],
        }
    }

    /// Deep cobalt night sky with crisp twinkling stars, cool horizon mist, and zero solar glare.
    pub fn starry_night() -> Self {
        let d = normalize3([0.35, -0.32, -0.88]);
        Self {
            sun: [d[0], d[1], d[2], 0.18],
            sun_colour: [0.42, 0.55, 0.88, 0.018],
            zenith_fog: [0.008, 0.014, 0.038, 0.007],
            horizon_fog: [0.025, 0.04, 0.085, 1.2],
            ground_fog: [0.006, 0.008, 0.016, 0.09],
            shafts: [0.0, 0.92, 0.65, 0.88],
            scatter: [0.0, 1.0, 0.35, 0.55],
            clock: [0.05, 0.0, 0.0, 0.0],
        }
    }

    /// Cool pastel sunrise with rose-gold horizon haze and soft morning rays.
    pub fn crisp_dawn() -> Self {
        let d = normalize3([0.58, 0.15, -0.80]);
        Self {
            sun: [d[0], d[1], d[2], 2.4],
            sun_colour: [1.0, 0.74, 0.48, 0.022],
            zenith_fog: [0.14, 0.25, 0.52, 0.0075],
            horizon_fog: [0.85, 0.62, 0.48, 1.0],
            ground_fog: [0.10, 0.09, 0.09, 0.075],
            shafts: [0.52, 0.93, 0.76, 0.90],
            scatter: [0.85, 0.0, 0.95, 0.48],
            clock: [0.25, 0.0, 0.0, 0.0],
        }
    }

    /// Bright coastal afternoon with crisp azure zenith and light sea-level aerial haze.
    pub fn harbor_afternoon() -> Self {
        let d = normalize3([-0.32, 0.68, -0.66]);
        Self {
            sun: [d[0], d[1], d[2], 3.6],
            sun_colour: [1.0, 0.95, 0.86, 0.018],
            zenith_fog: [0.18, 0.38, 0.82, 0.0032],
            horizon_fog: [0.56, 0.70, 0.88, 0.0],
            ground_fog: [0.16, 0.18, 0.20, 0.04],
            shafts: [0.30, 0.92, 0.74, 0.85],
            scatter: [0.12, 0.0, 0.85, 0.46],
            clock: [0.52, 0.0, 0.0, 0.0],
        }
    }

    /// Moody slate overcast storm with dense low fog and subdued diffuse sun.
    pub fn storm_overcast() -> Self {
        let d = normalize3([-0.25, 0.42, -0.87]);
        Self {
            sun: [d[0], d[1], d[2], 0.85],
            sun_colour: [0.68, 0.74, 0.82, 0.03],
            zenith_fog: [0.09, 0.11, 0.14, 0.016],
            horizon_fog: [0.22, 0.26, 0.30, 2.5],
            ground_fog: [0.06, 0.07, 0.08, 0.055],
            shafts: [0.18, 0.90, 0.60, 0.94],
            scatter: [0.05, 0.0, 0.50, 0.65],
            clock: [0.62, 0.0, 0.0, 0.0],
        }
    }

    /// Synthesizes atmospheric sky, sun, fog, and star parameters continuously from
    /// solar elevation and azimuth angles in radians (`0` elevation = horizon).
    pub fn from_sun_elevation(elevation_rad: f32, azimuth_rad: f32) -> Self {
        let (sin_el, cos_el) = sin_cos(elevation_rad);
        let (sin_az, cos_az) = sin_cos(azimuth_rad);
        let dir = normalize3([cos_el * sin_az, sin_el, cos_el * cos_az]);

        let day = smoothstep(-0.04, 0.38, sin_el);
        let dusk = 1.0 - smoothstep(0.0, 0.30, (sin_el - 0.09).abs());
        let night = smoothstep(-0.02, -0.18, sin_el);

        let night_zenith = [0.008, 0.014, 0.038];
        let dusk_zenith = [0.09, 0.14, 0.34];
        let day_zenith = [0.18, 0.38, 0.82];
        let zenith = mix3(
            mix3(night_zenith, dusk_zenith, smoothstep(-0.08, 0.10, sin_el)),
            day_zenith,
            day,
        );

        let night_horizon = [0.025, 0.04, 0.085];
        let dusk_horizon = [0.88, 0.44, 0.22];
        let day_horizon = [0.56, 0.70, 0.88];
        let horizon = mix3(
            mix3(night_horizon, dusk_horizon, smoothstep(-0.08, 0.08, sin_el)),
            day_horizon,
            day,
        );

        let ground = mix3(
            mix3([0.006, 0.008, 0.016], [0.08, 0.06, 0.05], 1.0 - night),
            [0.16, 0.18, 0.20],
            day,
        );

        let sun_col = mix3([1.0, 0.60, 0.26], [1.0, 0.95, 0.86], day);
        let sun_intensity = 0.18 * night + (2.4 + 1.2 * day) * (1.0 - night);
        let fog_density = 0.0032 + 0.005 * dusk + 0.0038 * night;
        let fog_falloff = 0.04 + 0.045 * dusk + 0.05 * night;
        let shaft_intensity = (0.30 + 0.38 * dusk) * (1.0 - night);
        let warmth = 0.12 * day + 1.05 * dusk;
        let tod = clamp_f32(
            0.5 + (elevation_rad / core::f32::consts::PI) * 0.5,
            0.0,
            1.0,
        );
        let disc = 0.018 + 0.006 * dusk;

        Self {
            sun: [dir[0], dir[1], dir[2], sun_intensity],
            sun_colour: [sun_col[0], sun_col[1], sun_col[2], disc],
            zenith_fog: [zenith[0], zenith[1], zenith[2], fog_density],
            horizon_fog: [horizon[0], horizon[1], horizon[2], 1.2],
            ground_fog: [ground[0], ground[1], ground[2], fog_falloff],
            shafts: [shaft_intensity, 0.93, 0.78, 0.92],
            scatter: [warmth, night, 0.9 + 0.2 * dusk, 0.5],
            clock: [tod, 0.0, 0.0, 0.0],
        }
    }

    pub fn with_sun_dir(mut self, dir: [f32; 3]) -> Self {
        let u = normalize3(dir);
        self.sun[0] = u[0];
        self.sun[1] = u[1];
        self.sun[2] = u[2];
        self
    }

    pub fn with_sun_intensity(mut self, intensity: f32) -> Self {
        self.sun[3] = intensity.max(0.0);
        self
    }

    pub fn with_sun_colour(mut self, colour: [f32; 3]) -> Self {
        self.sun_colour[0] = colour[0];
        self.sun_colour[1] = colour[1];
        self.sun_colour[2] = colour[2];
        self
    }

    pub fn with_sky(mut self, zenith: [f32; 3], horizon: [f32; 3], ground: [f32; 3]) -> Self {
        self.zenith_fog[0] = zenith[0];
        self.zenith_fog[1] = zenith[1];
        self.zenith_fog[2] = zenith[2];
        self.horizon_fog[0] = horizon[0];
        self.horizon_fog[1] = horizon[1];
        self.horizon_fog[2] = horizon[2];
        self.ground_fog[0] = ground[0];
        self.ground_fog[1] = ground[1];
        self.ground_fog[2] = ground[2];
        self
    }

    pub fn with_fog(mut self, density: f32, height: f32, falloff: f32) -> Self {
        self.zenith_fog[3] = density.max(0.0);
        self.horizon_fog[3] = height;
        self.ground_fog[3] = falloff.max(0.0);
        self
    }

    pub fn with_shafts(mut self, intensity: f32, decay: f32) -> Self {
        self.shafts[0] = intensity.max(0.0);
        self.shafts[1] = clamp_f32(decay, 0.5, 0.99);
        self
    }

    pub fn with_time_of_day(mut self, time_of_day: f32) -> Self {
        self.clock[0] = time_of_day;
        self
    }

    pub fn time_of_day(&self) -> f32 {
        self.clock[0]
    }

    /// A cumulus layer of `cover` (`0..=1`) and `scale`, slid `drift` downwind.
    pub fn with_clouds(mut self, cover: f32, scale: f32, drift: f32) -> Self {
        self.clock[1] = clamp_f32(cover, 0.0, 1.0);
        self.clock[2] = scale.max(0.05);
        self.clock[3] = drift;
        self
    }

    pub fn sun_dir(&self) -> [f32; 3] {
        [self.sun[0], self.sun[1], self.sun[2]]
    }

    pub fn sun_intensity(&self) -> f32 {
        self.sun[3]
    }

    pub fn sun_colour_rgb(&self) -> [f32; 3] {
        [self.sun_colour[0], self.sun_colour[1], self.sun_colour[2]]
    }

    pub fn sky_zenith(&self) -> [f32; 3] {
        [self.zenith_fog[0], self.zenith_fog[1], self.zenith_fog[2]]
    }

    pub fn sky_horizon(&self) -> [f32; 3] {
        [
            self.horizon_fog[0],
            self.horizon_fog[1],
            self.horizon_fog[2],
        ]
    }

    pub fn ground_colour(&self) -> [f32; 3] {
        [self.ground_fog[0], self.ground_fog[1], self.ground_fog[2]]
    }

    pub fn fog_density(&self) -> f32 {
        self.zenith_fog[3]
    }

    pub fn fog_height(&self) -> f32 {
        self.horizon_fog[3]
    }

    pub fn fog_falloff(&self) -> f32 {
        self.ground_fog[3]
    }

    pub fn shaft_intensity(&self) -> f32 {
        self.shafts[0]
    }

    pub fn shaft_decay(&self) -> f32 {
        self.shafts[1]
    }
}

mod fog_component {
    use super::*;
    components! { looks: [AtmosphericFog], }
}
pub use fog_component::list as atmosphere_fog_list;

impl Effect for AtmosphericFog {
    const NAME: &'static str = "atmospheric-fog";
    const DEPTH: bool = true;
    const GLOBALS: bool = true;
    const WGSL: &'static str = include_str!("fog.wgsl");
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "sun",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "sun_colour",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "zenith_fog",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "horizon_fog",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "ground_fog",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "shafts",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "scatter",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "clock",
            blend: ParameterKind::Blend,
        },
    ];

    fn parameters(&self, out: &mut Parameters) {
        out.vec4(self.sun);
        out.vec4(self.sun_colour);
        out.vec4(self.zenith_fog);
        out.vec4(self.horizon_fog);
        out.vec4(self.ground_fog);
        out.vec4(self.shafts);
        out.vec4(self.scatter);
        out.vec4(self.clock);
    }
}
