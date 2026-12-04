//! The wood's producer: the bark and the ground as meshes, the sprays, fronds,
//! sky, mist, dust and falling leaves as counted draws, and the sun's two depth
//! cascades, which it fits to the camera at each frame and reads in the scene.

use crate::grow::{self, Forest};
use crate::path;
use exact_game_core::{Camera, Lens, Tick, ViewId};
use exact_game_derive::Data;
use exact_game_render_core::{
    Batch, Blend, Changes, Draw, Fitted, FrameAt, GeometryId, Pass, PassTarget, PayloadId,
    Pipeline, PipelineId, Producer, Records, Registrar, Reported, Role, Sampled, VertexFormat,
    ViewMath,
};
use exact_gpu_device::Filter;

/// The wood's one look, in the world's scope. While it is published the wood is
/// drawn; withdrawn, it is not, and its cascades are not fitted.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Woods {
    pub version: u32,
    /// The tick the last gust began, or zero for none: the crowns sway hard and
    /// a flurry of leaves tears loose.
    pub gust: u32,
    /// How far along the lane (`z`) the eye stood when the gust began: the
    /// flurry falls about it.
    pub gust_at: f32,
}

exact_game_core::components! { looks: [Woods], }

impl Woods {
    /// The wood with no gust.
    pub const CALM: Woods = Woods {
        version: 1,
        gust: 0,
        gust_at: 0.0,
    };
}

/// The shaders, in one text.
const WGSL: &str = concat!(
    include_str!("shaders/common.wgsl"),
    include_str!("shaders/leaf.wgsl"),
    include_str!("shaders/bark.wgsl"),
    include_str!("shaders/ground.wgsl"),
    include_str!("shaders/fern.wgsl"),
    include_str!("shaders/air.wgsl"),
);

const LAYOUT: [VertexFormat; 4] = [
    VertexFormat::Float32x3,
    VertexFormat::Uint32,
    VertexFormat::Float32x2,
    VertexFormat::Uint32,
];

/// The cascades' names, nearest first, and their size.
const CASCADES: [&str; 2] = ["grove.sun0", "grove.sun1"];
const SHADOW_SIZE: u32 = 4096;
/// Where each cascade's slice of the view ends, metres from the eye.
const SPLITS: [f32; 3] = [0.0, 16.0, 120.0];
/// How far toward the sun a cascade reaches for what shades it.
const REACH: f32 = 220.0;

/// How many slices the mist is drawn in, motes of dust, and falling leaves.
pub const SLICES: u32 = 128;
pub const MOTES: u32 = 24_000;
pub const FALLING: u32 = 360;
/// Leaves a gust tears loose.
pub const FLURRY: u32 = 2400;

/// Record keys, one draw each.
const STATIC: u64 = 0;
const SPRAYS: u64 = 1;
const FRONDS: u64 = 2;
const FALLING_KEY: u64 = 3;
const SKY: u64 = 4;
const MIST: u64 = 5;
const DUST: u64 = 6;
const FLURRY_KEY: u64 = 7;
const PARTS: u32 = 8;

#[derive(Clone, Copy)]
struct Pipes {
    bark: PipelineId,
    bark_depth: PipelineId,
    ground: PipelineId,
    base: PipelineId,
    base_depth: PipelineId,
    spray: PipelineId,
    spray_depth: PipelineId,
    frond: PipelineId,
    frond_depth: PipelineId,
    falling: PipelineId,
    flurry: PipelineId,
    sky: PipelineId,
    mist: PipelineId,
    dust: PipelineId,
}

/// A behaviour of the producer broken on purpose, for a check to refuse
/// (LLP 1177.010 W1).
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroveFault {
    /// The wood is drawn the first time it is shown and never again.
    ForgetsTheWood,
    /// The cascades are fitted while the wood is withdrawn.
    FitsWhileHidden,
    /// A gust leaves the records as they were.
    GustUnwritten,
}

/// Draws the wood.
pub struct Grove {
    forest: Option<Forest>,
    pipes: Option<Pipes>,
    bark: Option<GeometryId>,
    ground: Option<GeometryId>,
    dummy: Option<GeometryId>,
    /// The sprays' and fronds' payload runs, written once at the first look
    /// and kept for the next.
    runs: Option<[PayloadId; 2]>,
    counts: [u32; 2],
    /// The gust the records carry, as their two words.
    gust: [u32; 2],
    live: bool,
    fault: Option<GroveFault>,
}

impl Default for Grove {
    fn default() -> Self {
        Self::new()
    }
}

impl Grove {
    /// Grows the wood: a few seconds of work, once.
    pub fn new() -> Grove {
        Grove {
            forest: Some(grow::grow()),
            pipes: None,
            bark: None,
            ground: None,
            dummy: None,
            runs: None,
            counts: [0; 2],
            gust: [0; 2],
            live: false,
            fault: None,
        }
    }

    /// The producer with a behaviour broken on purpose.
    #[doc(hidden)]
    pub fn seeded(fault: GroveFault) -> Grove {
        Grove {
            fault: Some(fault),
            ..Grove::new()
        }
    }
}

fn shadowed(mut p: Pipeline) -> Pipeline {
    for (n, name) in CASCADES.iter().enumerate() {
        p = p.samples(n as u32, name, Sampled::Depth);
    }
    p
}

impl Producer for Grove {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("grove");
        r.look::<Woods>();
        r.displayed_tick();
        r.deadline();
        r.payload(32);
        r.depth_passes(&CASCADES, [SHADOW_SIZE; 2]);
        r.comparison_sampler(1, Filter::Linear);
        r.shader(WGSL);
        // One text, whatever the wood: a baked bundle finds it by this part.
        r.shader_part(0, &[1]);
        let forest = self.forest.as_mut().expect("the wood, grown");
        let bark = core::mem::take(&mut forest.bark);
        let ground = core::mem::take(&mut forest.ground);
        self.bark = Some(r.geometry(&LAYOUT, bark.vertices, Some(bark.indices)));
        self.ground = Some(r.geometry(&LAYOUT, ground.vertices, Some(ground.indices)));
        self.dummy = Some(r.geometry(&[VertexFormat::Float32], vec![0; 4], None));
        let colour = |vs: &'static str, fs: &'static str| {
            Pipeline::new(Role::Color, vs, &[])
                .procedural()
                .fragment(fs)
                .linear()
        };
        let depth = |vs: &'static str, fs: &'static str| {
            Pipeline::new(Role::DepthOnly, vs, &[])
                .procedural()
                .fragment(fs)
                .depth_bias(0, 1.6)
        };
        let pipes = Pipes {
            bark: r.pipeline(shadowed(
                Pipeline::new(Role::Color, "bark_vertex", &LAYOUT)
                    .fragment("bark_fragment")
                    .linear()
                    .cull_back(),
            )),
            bark_depth: r.pipeline(
                Pipeline::new(Role::DepthOnly, "bark_depth_vertex", &LAYOUT).depth_bias(0, 1.6),
            ),
            ground: r.pipeline(shadowed(
                Pipeline::new(Role::Color, "ground_vertex", &LAYOUT)
                    .fragment("ground_fragment")
                    .linear()
                    .cull_back(),
            )),
            base: r.pipeline(
                Pipeline::new(Role::Color, "dummy_vertex", &[VertexFormat::Float32])
                    .fragment("dummy_fragment")
                    .linear(),
            ),
            base_depth: r.pipeline(Pipeline::new(
                Role::DepthOnly,
                "dummy_vertex",
                &[VertexFormat::Float32],
            )),
            spray: r.pipeline(shadowed(colour("spray_vertex", "spray_fragment"))),
            spray_depth: r.pipeline(depth("spray_depth_vertex", "spray_depth_fragment")),
            frond: r.pipeline(shadowed(colour("frond_vertex", "frond_fragment"))),
            frond_depth: r.pipeline(depth("frond_depth_vertex", "frond_depth_fragment")),
            falling: r.pipeline(shadowed(colour("falling_vertex", "falling_fragment"))),
            flurry: r.pipeline(shadowed(colour("flurry_vertex", "falling_fragment"))),
            sky: r.pipeline(colour("sky_vertex", "sky_fragment").depth_write(false)),
            mist: r.pipeline(shadowed(
                colour("mist_vertex", "mist_fragment")
                    .blend(Blend::Add)
                    .depth_write(false),
            )),
            dust: r.pipeline(shadowed(
                colour("dust_vertex", "dust_fragment")
                    .blend(Blend::Add)
                    .depth_write(false),
            )),
        };
        self.pipes = Some(pipes);
    }

    fn until(&self, _view: ViewId) -> Option<Tick> {
        self.live.then_some(Tick(u64::MAX))
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, value) in changes.of::<Woods>() {
            let Some(woods) = value else {
                for part in 0..PARTS {
                    out.remove(owner, part);
                }
                self.live = false;
                continue;
            };
            let gust = [woods.gust, woods.gust_at.to_bits()];
            let unwritten = self.fault == Some(GroveFault::GustUnwritten);
            if self.live && (gust == self.gust || unwritten) {
                continue;
            }
            self.gust = gust;
            let forgets = self.fault == Some(GroveFault::ForgetsTheWood);
            let [sprays, fronds] = match (self.runs, self.forest.take()) {
                (Some(_), _) if forgets => continue,
                (Some(runs), _) => runs,
                (None, Some(forest)) => {
                    let sprays = out.payloads(forest.sprays.len() as u32);
                    for (i, item) in forest.sprays.iter().enumerate() {
                        out.payload_at(sprays, i as u32, &item.bytes());
                    }
                    let fronds = out.payloads(forest.fronds.len() as u32);
                    for (i, item) in forest.fronds.iter().enumerate() {
                        out.payload_at(fronds, i as u32, &item.bytes());
                    }
                    self.counts = [forest.sprays.len() as u32, forest.fronds.len() as u32];
                    self.runs = Some([sprays, fronds]);
                    [sprays, fronds]
                }
                (None, None) => continue,
            };
            // Whatever the wind moves reads the gust from its record's words.
            let gusty = |key: u64| Draw::new(key).words(gust);
            out.set(owner, STATIC as u32, gusty(STATIC));
            out.set(
                owner,
                SPRAYS as u32,
                gusty(SPRAYS).payload(sprays).count(self.counts[0]),
            );
            out.set(
                owner,
                FRONDS as u32,
                gusty(FRONDS).payload(fronds).count(self.counts[1]),
            );
            out.set(
                owner,
                FALLING_KEY as u32,
                Draw::new(FALLING_KEY).count(FALLING),
            );
            out.set(owner, FLURRY_KEY as u32, gusty(FLURRY_KEY).count(FLURRY));
            out.set(owner, SKY as u32, Draw::new(SKY).count(1));
            out.set(owner, MIST as u32, Draw::new(MIST).count(SLICES));
            out.set(owner, DUST as u32, Draw::new(DUST).count(MOTES));
            self.live = true;
        }
    }

    fn fit(&mut self, at: &FrameAt, out: &mut Fitted<'_>) {
        if !self.live && self.fault != Some(GroveFault::FitsWhileHidden) {
            return;
        }
        let aspect = at.pixels[0] as f32 / at.pixels[1].max(1) as f32;
        for (n, matrix) in cascades(&at.camera, aspect).into_iter().enumerate() {
            out.camera(n, matrix);
        }
    }

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        let (Some(p), Some(bark), Some(ground), Some(dummy)) =
            (self.pipes, self.bark, self.ground, self.dummy)
        else {
            return;
        };
        if !self.live {
            return;
        }
        let one = |k: u64| k..k + 1;
        match role {
            Role::DepthOnly => {
                if !pass.name().starts_with("grove.sun") {
                    return;
                }
                pass.draw(Batch::new(p.bark_depth, bark).keys(one(STATIC)));
                pass.draw(
                    Batch::new(p.base_depth, dummy)
                        .counted(p.spray_depth, SPRAY_VERTICES)
                        .keys(one(SPRAYS)),
                );
                pass.draw(
                    Batch::new(p.base_depth, dummy)
                        .counted(p.frond_depth, FROND_VERTICES)
                        .keys(one(FRONDS)),
                );
            }
            _ => {
                if !matches!(pass.target(), PassTarget::Linear(..)) || pass.post().is_some() {
                    return;
                }
                pass.draw(Batch::new(p.ground, ground).keys(one(STATIC)));
                pass.draw(Batch::new(p.bark, bark).keys(one(STATIC)));
                pass.draw(
                    Batch::new(p.base, dummy)
                        .counted(p.spray, SPRAY_VERTICES)
                        .keys(one(SPRAYS)),
                );
                pass.draw(
                    Batch::new(p.base, dummy)
                        .counted(p.frond, FROND_VERTICES)
                        .keys(one(FRONDS)),
                );
                pass.draw(
                    Batch::new(p.base, dummy)
                        .counted(p.falling, 6)
                        .keys(one(FALLING_KEY)),
                );
                pass.draw(
                    Batch::new(p.base, dummy)
                        .counted(p.flurry, 6)
                        .keys(one(FLURRY_KEY)),
                );
                pass.draw(Batch::new(p.base, dummy).counted(p.sky, 3).keys(one(SKY)));
                pass.draw(Batch::new(p.base, dummy).counted(p.mist, 6).keys(one(MIST)));
                pass.draw(Batch::new(p.base, dummy).counted(p.dust, 6).keys(one(DUST)));
            }
        }
    }

    fn report(&self, _view: &ViewMath, _out: &mut Reported<'_>) {}
}

/// A spray is two folded halves, two rows of two triangles each.
const SPRAY_VERTICES: u32 = 24;

/// A frond is a strip of this many segments, two triangles each.
const FROND_SEGMENTS: u32 = 14;
const FROND_VERTICES: u32 = FROND_SEGMENTS * 6;

/// Each cascade's matrix, world to clip column by column with depth reversed:
/// a box across the sun around the sphere that holds its slice of the view,
/// snapped to whole texels so the shadows of a still wood stand still, and
/// reaching far toward the sun for what shades it.
fn cascades(camera: &Camera, aspect: f32) -> [[f32; 16]; 2] {
    let toward = grow::V3::new(path::SUN[0], path::SUN[1], path::SUN[2]);
    let (tan_y, near) = match camera.lens {
        Lens::Perspective { fov_y, near, .. } => ((fov_y * 0.5).tan(), near),
        _ => (0.5, 0.1),
    };
    let tan_x = tan_y * aspect;
    let q = camera.pose.rotation;
    let rot = |v: exact_game_core::math::Vec3| {
        let r = q.rotate(v);
        grow::V3::new(r.x, r.y, r.z)
    };
    let (right, up, back) = (
        rot(exact_game_core::math::Vec3::X),
        rot(exact_game_core::math::Vec3::Y),
        rot(exact_game_core::math::Vec3::Z),
    );
    let eye = camera.pose.translation;
    let eye = grow::V3::new(eye.x, eye.y, eye.z);
    let x_axis = grow::V3::Y.cross(toward).normalize();
    let y_axis = toward.cross(x_axis);
    let mut out = [[0.0f32; 16]; 2];
    for (i, matrix) in out.iter_mut().enumerate() {
        let (a, b) = (SPLITS[i].max(near), SPLITS[i + 1]);
        let mut corners = Vec::with_capacity(8);
        for d in [a, b] {
            for sx in [-1.0, 1.0] {
                for sy in [-1.0, 1.0] {
                    corners.push(right * (sx * tan_x * d) + up * (sy * tan_y * d) - back * d);
                }
            }
        }
        let centre = corners.iter().fold(grow::V3::default(), |s, c| s + *c) * 0.125;
        let radius = corners
            .iter()
            .fold(0.0f32, |r, c| r.max((*c - centre).length()));
        let radius = (radius * 1.02 * 16.0).ceil() / 16.0;
        let world = eye + centre;
        let texel = 2.0 * radius / SHADOW_SIZE as f32;
        let snap = |v: f32| (v / texel).round() * texel;
        let (cx, cy) = (snap(x_axis.dot(world)), snap(y_axis.dot(world)));
        let low = toward.dot(world) - radius;
        let high = toward.dot(world) + radius + REACH;
        let rows = [
            (x_axis * (1.0 / radius), -cx / radius),
            (y_axis * (1.0 / radius), -cy / radius),
            (toward * (1.0 / (high - low)), -low / (high - low)),
        ];
        for (r, (axis, constant)) in rows.into_iter().enumerate() {
            for (c, value) in [axis.x, axis.y, axis.z, constant].into_iter().enumerate() {
                matrix[c * 4 + r] = value;
            }
        }
        matrix[15] = 1.0;
    }
    out
}
