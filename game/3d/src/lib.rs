//! Lit 3D (LLP 1183.007): solids of a physically based material under a sun, a
//! fill and the environment, drawn into a lit view's float scene.
//!
//! A game gives a [`Solids`] producer its shapes ([`Shape`]: the primitives, or
//! its own) and its materials ([`Material`]), lists [`list`] in its registration,
//! and writes looks in `present`: a [`Solid`] on each thing drawn, and once, in
//! the world's scope, a [`Sun`], a [`Fill`] and an [`Environment`]. A solid is
//! drawn at its owner's pose: an entity's world pose, or an instance's `Place`.
//!
//! Shading is in linear light with physical units: illuminance in lux, sky,
//! emission and the scene's values in candela a square metre. A lit view
//! (`View::lit`) under a `Post::lit` producer draws solids; its effects expose
//! and tone-map the scene (`Grade`, `ToneMap`). A view that is not lit does not
//! show them.
//!
//! Every owner of a material shares its payload; a solid that overrides a
//! parameter ([`Override`]) has one of its own. The crate saves nothing.
//!
//! Single-piece procedural [`Shape`] constructors (`beveled_cuboid`, `wedge`,
//! `gable_roof`, `arch`, `extrude_polygon`, `lathe`, `heightfield`,
//! `try_heightfield_bounds`, `grass_tuft`, `boulder`, `canopy`, `ribbon`) live
//! here so LTO dead-strips unused constructors with zero overhead (`P9`). For
//! opt-in multi-part compound mesh composition with positioned, oriented,
//! per-vertex-coloured sub-parts, use `exact-game-mesh-gen::MeshBuilder`
//! (`LLP 1233.000` D4.1).
//!
//! The sun casts shadows when it says so ([`Sun::shadows`]) and the producer
//! was given cascades ([`Solids::shadows`]): up to three depth passes, each
//! fitted at every frame to a slice of the depth the view's camera sees at that
//! frame, snapped to its texels so a still scene's shadows stand still.
#![forbid(unsafe_code)]

// The web release hook reports ordinary panics by code. Keep the check and its
// remedy without linking float formatting for values only development can show.
macro_rules! assert_with_values {
    ($valid:expr, $summary:literal, $detail:literal) => {
        #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
        assert!($valid, $summary);
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        assert!($valid, $detail);
    };
}

mod animate;
mod arch;
pub use arch::MAX_HEIGHTFIELD_VERTICES;
mod sockets;
pub use sockets::{list as socket_list, AtJoint};
mod cascade;
pub use animate::{animation_list, Animate, AnimationState};
pub use cascade::{shadow_receiver_wgsl, SHADOW_PASSES};
mod finishes;
pub use finishes::FINISHES;
mod bounce;
pub use bounce::{list as bounce_list, BouncePatch, DiffuseBounce};
mod cloud_shadow;
pub use cloud_shadow::{cloud_shadow_list, CloudShadow, SceneLighting, CLOUD_SHADOW_WGSL};
mod clusters;
mod effects;
pub use effects::{effects_list, Atmosphere, GrowTrack, SurfaceEffect, SurfacePattern};
mod glow;
#[doc(hidden)]
pub use glow::{drawn as glow_drawn, encode as glow_words};
pub use glow::{list as glow_list, Glow};
mod ibl;
pub use ibl::EnvironmentMap;
mod lamps;
pub use lamps::{list as lamp_list, Lamp, Spot};
#[cfg(debug_assertions)]
pub use lamps::{ClusterFault, ClusterWork};
mod local_shadows;
#[cfg(debug_assertions)]
pub use local_shadows::LocalShadowFault;
pub use local_shadows::{
    list as local_shadow_list, LampShadow, LocalShadowWork, LocalShadows, MAX_SPOT_OUTER,
};
mod panes;
mod particles;
mod presets;
pub use particles::{
    particles_list, Emitter3D, ParticleBlend, ParticleShape, Particles3D, SpawnShape,
};
pub use presets::Lighting;
mod producer;
pub mod shadow_quality;
pub use shadow_quality::{
    cascade_room, check_cascade_room_invariant, ShadowQualityFault, DEFAULT_HIGH_FILTER_RADIUS,
    HIGH_CASCADE_BLEND_FRAC, MAX_FILTER_RADIUS, MIN_FILTER_RADIUS, SHADOW_HIGH_CORE_WGSL,
};
mod shapes;
mod text;

use exact_game_core::components;
use exact_game_core::math::Vec3;

pub use producer::models::{Animated, ArrivalFault, ModelArrival, ModelAssets, ModelLook};
#[doc(hidden)]
pub use producer::SolidsFault;
pub use producer::{Solids, MODEL_PARTS, RESERVED_PARTS};
pub use shapes::{Shape, Vertex};

/// A shape a [`Solids`] producer was given: its place among them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ShapeId(pub u32);

/// A material a [`Solids`] producer was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MaterialId(pub u32);

/// How a material's alpha is used.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AlphaMode {
    /// Alpha is ignored.
    Opaque,
    /// A fragment whose alpha is below the threshold is not drawn.
    CutOut(f32),
    /// Covers what is behind by its alpha, drawn after every opaque surface,
    /// farthest first by its owner's place, and written to no depth: a pane. It
    /// casts no shadow. Panes are ordered by their owners' places alone: one
    /// larger than the distance between two places, or one through another,
    /// can be drawn in the wrong order; split it. A producer draws panes once
    /// told it does ([`Solids::panes`]).
    Blended,
}

/// A physically based material, metallic and roughness (LLP 1183.007 L7), without
/// pictures. Colours are linear.
///
/// It is made by [`Material::new`] and its methods, so it can gain a field
/// (pictures, whether it casts and receives shadows) without breaking a game:
///
/// ```no_run
/// use exact_game_3d::{AlphaMode, Material};
/// let leaf = Material::new([0.2, 0.6, 0.2]).alpha(AlphaMode::CutOut(0.5));
/// let gold = Material::new([1.0, 0.78, 0.34]).metallic(1.0).roughness(0.3);
/// # let _ = (leaf.double_sided(true), gold);
/// ```
///
/// A literal is refused outside this crate:
///
/// ```compile_fail
/// use exact_game_3d::{AlphaMode, Material};
/// let m = Material {
///     base: [1.0; 4],
///     metallic: 0.0,
///     roughness: 0.5,
///     emissive: [0.0; 3],
///     alpha: AlphaMode::Opaque,
///     double_sided: false,
///     casts: true,
///     receives: true,
/// };
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Material {
    /// Base colour and alpha, each in 0..=1.
    pub base: [f32; 4],
    /// 0 for a dielectric, 1 for a metal.
    pub metallic: f32,
    /// 0 is a mirror, 1 fully rough.
    pub roughness: f32,
    /// Light the surface gives off, in candela a square metre.
    pub emissive: [f32; 3],
    pub alpha: AlphaMode,
    /// Whether its back faces are drawn, lit from their own side.
    pub double_sided: bool,
    /// Whether it casts the sun's shadow. A blended material never does.
    pub casts: bool,
    /// Whether the sun's shadow falls on it.
    pub receives: bool,
    /// Optional procedural world-space grid `(cell_m, line_width_m, darken)`.
    pub grid: [f32; 3],
    /// Optional clearcoat specular strength (`0..=1`).
    pub clearcoat: f32,
    /// Optional Fresnel rim highlight strength (`0..=2`).
    pub rim: f32,
    /// Optional wind sway amplitude (`0` disables).
    pub sway: f32,
    /// Optional dithered opacity (`1.0` fully opaque).
    pub opacity: f32,
    /// Optional GPU-animated surface effect.
    pub surface_fx: SurfaceEffect,
    /// Optional procedural world-space PBR surface pattern (requires [`Solids::effects`]).
    pub pattern: SurfacePattern,
    /// Feature scale in metres for [`Self::pattern`] (`0.125..=15.875`).
    pub pattern_scale: f32,
    /// Blend strength for [`Self::pattern`] (`0.0..=1.0`).
    pub pattern_strength: f32,
    /// Backlit foliage subsurface translucency (`0.0..=1.0`, requires [`Solids::translucency`]).
    pub translucency: f32,
}

impl Material {
    /// An opaque, single-sided dielectric of `base` colour, roughness one half,
    /// giving off nothing, which casts and receives shadows.
    pub fn new(base: [f32; 3]) -> Material {
        Material {
            base: [base[0], base[1], base[2], 1.0],
            metallic: 0.0,
            roughness: 0.5,
            emissive: [0.0; 3],
            alpha: AlphaMode::Opaque,
            double_sided: false,
            casts: true,
            receives: true,
            grid: [0.0; 3],
            clearcoat: 0.0,
            rim: 0.0,
            sway: 0.0,
            opacity: 1.0,
            surface_fx: SurfaceEffect::None,
            pattern: SurfacePattern::None,
            pattern_scale: 1.0,
            pattern_strength: 0.0,
            translucency: 0.0,
        }
    }

    pub fn metallic(mut self, metallic: f32) -> Material {
        self.metallic = metallic;
        self
    }

    pub fn roughness(mut self, roughness: f32) -> Material {
        self.roughness = roughness;
        self
    }

    pub fn emissive(mut self, emissive: [f32; 3]) -> Material {
        self.emissive = emissive;
        self
    }

    pub fn alpha(mut self, alpha: AlphaMode) -> Material {
        self.alpha = alpha;
        self
    }

    pub fn double_sided(mut self, double_sided: bool) -> Material {
        self.double_sided = double_sided;
        self
    }

    pub fn casts(mut self, casts: bool) -> Material {
        self.casts = casts;
        self
    }

    pub fn receives(mut self, receives: bool) -> Material {
        self.receives = receives;
        self
    }

    /// Procedural anti-aliased world-space grid lines on XZ (requires [`Solids::effects`]).
    pub fn grid(mut self, cell_meters: f32, line_width: f32, darken: f32) -> Material {
        self.grid = [cell_meters, line_width, darken];
        self
    }

    pub fn clearcoat(mut self, clearcoat: f32) -> Material {
        self.clearcoat = clearcoat;
        self
    }

    pub fn rim(mut self, rim: f32) -> Material {
        self.rim = rim;
        self
    }

    pub fn sway(mut self, sway: f32) -> Material {
        self.sway = sway;
        self
    }

    pub fn opacity(mut self, opacity: f32) -> Material {
        self.opacity = opacity;
        self
    }

    pub fn surface_fx(mut self, effect: SurfaceEffect) -> Material {
        self.surface_fx = effect;
        self
    }

    /// World-space procedural PBR surface pattern with triplanar albedo, roughness,
    /// and analytic bump normal perturbation (requires [`Solids::effects`]).
    ///
    /// `scale` is the feature size in metres (`0.125..=15.875`) and `strength` is
    /// the blend intensity (`0.0..=1.0`).
    pub fn pattern(mut self, pattern: SurfacePattern, scale: f32, strength: f32) -> Material {
        self.pattern = pattern;
        self.pattern_scale = scale;
        self.pattern_strength = strength;
        self
    }

    /// Backlit foliage subsurface translucency (`0.0..=1.0`, requires [`Solids::translucency`]).
    pub fn translucency(mut self, translucency: f32) -> Material {
        self.translucency = translucency;
        self
    }
}

/// Parameters one solid draws with in place of its material's: a team's colour.
/// Each that is `None` is the material's.
#[derive(Clone, Copy, Debug, Default, PartialEq, exact_game_core::Data)]
pub struct Override {
    pub base: Option<[f32; 4]>,
    pub metallic: Option<f32>,
    pub roughness: Option<f32>,
    pub clearcoat: Option<f32>,
    pub translucency: Option<f32>,
    pub pattern_scale: Option<f32>,
    pub pattern_strength: Option<f32>,
    pub emissive: Option<[f32; 3]>,
}

/// A shape drawn with a material at its owner's pose.
#[derive(Clone, Debug, PartialEq)]
pub struct Solid {
    pub shape: ShapeId,
    pub material: MaterialId,
    pub over: Override,
}

impl Solid {
    /// `shape` drawn with `material` as it is.
    pub fn new(shape: ShapeId, material: MaterialId) -> Solid {
        Solid {
            shape,
            material,
            over: Override::default(),
        }
    }

    /// Draws with this base colour and alpha in place of the material's.
    pub fn base(mut self, base: [f32; 4]) -> Solid {
        self.over.base = Some(base);
        self
    }

    /// Draws with this linear emission (cd/m²) in place of the material's.
    pub fn emissive(mut self, emissive: [f32; 3]) -> Solid {
        self.over.emissive = Some(emissive);
        self
    }
}

/// The sun: parallel light from one direction. One a world.
#[derive(Clone, Debug, PartialEq)]
pub struct Sun {
    /// The direction its light travels, from the sun into the scene.
    pub direction: Vec3,
    /// Linear, multiplying the illuminance: white is `[1.0; 3]`.
    pub colour: [f32; 3],
    /// On a surface facing it, in lux.
    pub illuminance: f32,
    /// Whether it casts shadows, which the producer draws through the cascades
    /// it was given ([`Solids::shadows`]); a producer given none refuses a sun
    /// that casts.
    pub shadows: bool,
}

impl Sun {
    /// White light travelling along `direction`, of `illuminance` lux, casting no
    /// shadow.
    pub fn new(direction: Vec3, illuminance: f32) -> Sun {
        Sun {
            direction,
            colour: [1.0; 3],
            illuminance,
            shadows: false,
        }
    }

    pub fn colour(mut self, colour: [f32; 3]) -> Sun {
        self.colour = colour;
        self
    }

    pub fn shadows(mut self, shadows: bool) -> Sun {
        self.shadows = shadows;
        self
    }
}

/// Directional shadow filtering quality (`LLP 1232.000 D5`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShadowQuality {
    /// Existing 4-tap `±0.5`-texel PCF, fixed normal lean, `ROOM = 5.0` (byte-identical default, `P9`).
    #[default]
    Standard,
    /// 12-tap IGN-rotated Vogel-disk PCF, uniform-control-flow UV-space RPDB,
    /// `ROOM = filter_radius + 3.25`, and 10% cascade cross-fading + outer fadeout.
    High,
}

/// The sun's cascades: how many (one to three), each's side in texels, and how
/// far from the camera they reach, in metres. Made by [`Shadows::new`] and its
/// methods, so it can gain a field.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Shadows {
    pub cascades: u32,
    pub size: u32,
    pub distance: f32,
    pub quality: ShadowQuality,
    pub filter_radius: f32,
}

impl Shadows {
    /// Three cascades of 2,048 texels a side, reaching 50 metres.
    pub fn new() -> Shadows {
        Shadows {
            cascades: 3,
            size: 2048,
            distance: 50.0,
            quality: ShadowQuality::Standard,
            filter_radius: DEFAULT_HIGH_FILTER_RADIUS,
        }
    }

    pub fn cascades(mut self, cascades: u32) -> Shadows {
        self.cascades = cascades;
        self
    }

    pub fn size(mut self, size: u32) -> Shadows {
        self.size = size;
        self
    }

    pub fn distance(mut self, distance: f32) -> Shadows {
        self.distance = distance;
        self
    }

    /// Selects directional shadow filtering quality (`LLP 1232.000 D5`).
    pub fn quality(mut self, quality: ShadowQuality) -> Shadows {
        self.quality = quality;
        self
    }

    /// Sets the Vogel-disk filter radius in shadow-map texels for [`ShadowQuality::High`]
    /// (`0.5..=6.0`, default `2.5`; validated fail-closed on [`Solids::shadows`], `P13`).
    pub fn filter_radius(mut self, texels: f32) -> Shadows {
        self.filter_radius = texels;
        self
    }
}

impl Default for Shadows {
    fn default() -> Shadows {
        Shadows::new()
    }
}

/// A second parallel light, which never casts a shadow. One a world.
#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    /// The direction its light travels.
    pub direction: Vec3,
    pub colour: [f32; 3],
    /// In lux.
    pub illuminance: f32,
}

impl Fill {
    pub fn new(direction: Vec3, illuminance: f32) -> Fill {
        Fill {
            direction,
            colour: [1.0; 3],
            illuminance,
        }
    }

    pub fn colour(mut self, colour: [f32; 3]) -> Fill {
        self.colour = colour;
        self
    }
}

/// Fog by distance and by height: its density at `base` height, falling by
/// `falloff` each metre above it. Its colour is the horizon's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fog {
    /// Extinction at the base height, a metre.
    pub density: f32,
    /// How fast density falls with height, a metre; zero fogs by distance alone.
    pub falloff: f32,
    /// The height, in metres, at which density is `density`.
    pub base: f32,
}

/// The sky and what it lights: one a world. Colours are luminances in candela a
/// square metre, linear.
#[derive(Clone, Debug, PartialEq)]
pub struct Environment {
    /// The sky straight up.
    pub zenith: [f32; 3],
    /// The sky at the horizon, and the fog's colour.
    pub horizon: [f32; 3],
    /// Below the horizon.
    pub ground: [f32; 3],
    /// The sun disc's angular radius in radians, drawn where the [`Sun`] is; zero
    /// draws none.
    pub sun_disc: f32,
    /// Scales the light the sky and the ground give surfaces: one is what they
    /// show.
    pub ambient: f32,
    pub fog: Fog,
}

impl Environment {
    /// A clear day: a blue zenith, a pale horizon, a warm ground, the sun's own
    /// disc and a light haze.
    pub fn day() -> Environment {
        Environment {
            zenith: [2200.0, 3800.0, 7000.0],
            horizon: [6500.0, 7500.0, 8500.0],
            ground: [2600.0, 2400.0, 2100.0],
            sun_disc: 0.0047,
            ambient: 1.0,
            fog: Fog {
                density: 0.0005,
                falloff: 0.02,
                base: 0.0,
            },
        }
    }
}

components! {
    looks: [Solid, Sun, Fill, Environment, ModelLook],
}
