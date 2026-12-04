//! Showstopper V — Cliff Citadel (LLP 1208.009): a cathedral town on a cliff
//! plateau under a lit cumulus sky, waterfalls into a misted chasm, a bridge
//! and gatehouse the camera flies through, and a quarter on fire whose smoke
//! drifts over the roofs. Tap the roofs to kindle more.

use crate::citadel_mesh::{fall_feet, gate_centre, plateau_top, CATHEDRAL, FLOOR_Y, RIM_Y};
use crate::shapes::{kit_ids, Kit, Slot};
use exact_game_3d::{
    Emitter3D, Environment, Fill, Fog, Lamp, ParticleBlend, ParticleShape, Solid, SpawnShape, Sun,
};
use exact_game_atmosphere::{AgxToneMap, AtmosphericFog, RadianceCascades};
use exact_game_core::math::{sin_cos, sqrt, Pose, Vec3};
use exact_game_core::*;
use exact_game_post::{AmbientOcclusion, Bloom, ViewPost};
use exact_game_render_core::Place;

/// At most this many fires burn at once; a new one puts out the oldest.
pub const MAX_FIRES: usize = 8;

/// The fires burning in the town, kept in kindling order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct CitadelFires {
    pub at: [Vec3; MAX_FIRES],
    pub kindled: [u64; MAX_FIRES],
    pub count: u8,
    pub next: u8,
}

impl CitadelFires {
    pub fn kindle(&mut self, at: Vec3, tick: u64) {
        let slot = self.next as usize % MAX_FIRES;
        self.at[slot] = at;
        self.kindled[slot] = tick;
        self.next = ((slot + 1) % MAX_FIRES) as u8;
        self.count = (self.count + 1).min(MAX_FIRES as u8);
    }
}

/// Roofs the "Kindle" button sets alight in turn, through the burning quarter.
const KINDLING: [(f32, f32); 8] = [
    (5.4, -7.6),
    (7.2, -10.4),
    (4.2, -11.6),
    (8.0, -5.2),
    (-4.6, -9.8),
    (-6.8, -3.0),
    (3.0, 1.6),
    (-2.4, 0.8),
];

fn roof_fire(x: f32, z: f32) -> Vec3 {
    Vec3::new(x, plateau_top(x, z) + 1.5, z)
}

pub fn setup(w: &mut World, tick: u64) {
    let mut fires = CitadelFires::default();
    for (x, z) in KINDLING.iter().take(4) {
        fires.kindle(roof_fire(*x, *z), tick);
    }
    w.insert_resource(fires);
}

/// Kindles the next roof in turn.
pub fn kindle_next(w: &mut World, serial: u32, tick: u64) {
    let (x, z) = KINDLING[serial as usize % KINDLING.len()];
    w.resource_mut::<CitadelFires>()
        .kindle(roof_fire(x, z), tick);
}

/// Kindles the roof a tap ray first reaches over the town, if it reaches one.
pub fn kindle_at_ray(w: &mut World, origin: Vec3, dir: Vec3, tick: u64) -> bool {
    let mut t = 2.0;
    while t < 120.0 {
        let p = origin + dir * t;
        let ground = plateau_top(p.x, p.z);
        if ground > FLOOR_Y && p.y <= ground + 1.6 {
            w.resource_mut::<CitadelFires>()
                .kindle(Vec3::new(p.x, ground + 1.5, p.z), tick);
            return true;
        }
        if p.y < FLOOR_Y {
            return false;
        }
        t += 0.25;
    }
    false
}

/// One key of the flight: seconds into the loop, the eye and what it looks at.
type Key = (f32, Vec3, Vec3);

/// The flight's period in seconds.
pub const FLIGHT_SECONDS: f32 = 40.0;

fn keys() -> [Key; 9] {
    let g = gate_centre();
    let street = |x: f32| plateau_top(x, g.z) + 1.3;
    let eye_y = g.y + 1.15;
    let v = Vec3::new;
    let (cx, front) = CATHEDRAL;
    [
        (0.0, v(-46.0, 16.0, 26.0), v(-8.0, 8.0, -6.0)),
        (7.0, v(-25.0, 10.0, 9.0), v(-15.0, 6.5, -5.0)),
        (12.0, v(-17.5, eye_y + 0.3, g.z + 0.2), v(g.x, eye_y, g.z)),
        (
            16.0,
            v(g.x - 5.5, eye_y, g.z),
            v(g.x + 6.0, eye_y + 0.2, g.z),
        ),
        (
            18.5,
            v(g.x + 1.8, street(g.x + 1.8) + 0.4, g.z),
            v(cx + 2.0, 17.0, front - 5.0),
        ),
        (21.5, v(-7.0, 15.0, 2.5), v(cx, 13.0, front - 5.0)),
        (25.5, v(-1.0, 19.0, 8.0), v(cx, 12.0, front - 5.0)),
        (30.0, v(11.0, 18.0, 3.0), v(cx, 11.0, -8.0)),
        (34.5, v(22.0, 13.0, 26.0), v(0.0, 9.0, -6.0)),
    ]
}

fn catmull(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32) -> Vec3 {
    let t2 = t * t;
    let t3 = t2 * t;
    (p1 * 2.0
        + (p2 - p0) * t
        + (p0 * 2.0 - p1 * 5.0 + p2 * 4.0 - p3) * t2
        + (p1 * 3.0 - p0 - p2 * 3.0 + p3) * t3)
        * 0.5
}

/// The eye and its target `seconds` into the looping flight.
pub fn flight(seconds: f32) -> (Vec3, Vec3) {
    let k = keys();
    let n = k.len();
    let s = seconds.rem_euclid(FLIGHT_SECONDS);
    let mut i = n - 1;
    for j in 0..n {
        let end = if j + 1 < n {
            k[j + 1].0
        } else {
            FLIGHT_SECONDS
        };
        if s >= k[j].0 && s < end {
            i = j;
            break;
        }
    }
    let end = if i + 1 < n {
        k[i + 1].0
    } else {
        FLIGHT_SECONDS
    };
    let u = (s - k[i].0) / (end - k[i].0).max(1e-3);
    // Ease within each leg, so the camera settles at the gate and the spire.
    let u = u * u * (3.0 - 2.0 * u) * 0.35 + u * 0.65;
    let at = |d: isize| k[((i as isize + d).rem_euclid(n as isize)) as usize];
    let eye = catmull(at(-1).1, at(0).1, at(1).1, at(2).1, u);
    let target = catmull(at(-1).2, at(0).2, at(1).2, at(2).2, u);
    (eye, target)
}

fn norm3(v: Vec3) -> Vec3 {
    let l = sqrt(v.x * v.x + v.y * v.y + v.z * v.z);
    if l <= 1e-9 {
        Vec3::Y
    } else {
        v * (1.0 / l)
    }
}

/// Toward the sun: low in the west-south-west, so the west faces and the
/// cathedral's front take the gold and the shadows reach east over the roofs.
fn to_sun() -> Vec3 {
    norm3(Vec3::new(-0.72, 0.36, 0.36))
}

pub fn fog(ticks: u64) -> AtmosphericFog {
    let d = to_sun();
    let mut f = AtmosphericFog::golden_dusk();
    f.sun = [d.x, d.y, d.z, 3.0];
    f.sun_colour = [1.0, 0.64, 0.34, 0.02];
    f.zenith_fog = [0.12, 0.21, 0.42, 0.006];
    // Mist pooled in the chasm, thin at the roofs, haze on the far peaks.
    f.horizon_fog = [0.80, 0.68, 0.56, FLOOR_Y + 2.0];
    f.ground_fog = [0.07, 0.07, 0.07, 0.11];
    f.shafts = [0.9, 0.94, 0.76, 0.9];
    f.scatter = [1.2, 0.0, 1.0, 0.5];
    f.with_clouds(0.6, 0.6, ticks as f32 / 60.0 * 0.004)
}

pub fn present_global(read: &Read, out: &mut GlobalOut<'_>, ticks: u64) {
    let kit: Kit = kit_ids();
    let f = fog(ticks);
    let sun_col = [f.sun_colour[0], f.sun_colour[1], f.sun_colour[2]];
    out.instance("cit_sun")
        .look(Sun::new(-to_sun(), 3.1).colour(sun_col).shadows(true));
    out.instance("cit_fill").look(Fill {
        direction: norm3(Vec3::new(0.5, -0.45, -0.6)),
        colour: [0.42, 0.56, 0.95],
        illuminance: 0.45,
    });
    out.instance("cit_env").look(Environment {
        zenith: [f.zenith_fog[0], f.zenith_fog[1], f.zenith_fog[2]],
        horizon: [
            f.horizon_fog[0] * 0.36,
            f.horizon_fog[1] * 0.36,
            f.horizon_fog[2] * 0.4,
        ],
        ground: [0.06, 0.06, 0.05],
        ambient: 0.34,
        sun_disc: 0.0,
        fog: Fog {
            density: 0.0,
            falloff: 0.0,
            base: 0.0,
        },
    });

    for (name, shape, mat) in [
        ("cit_stone", kit.cit_stone, kit.cit_masonry),
        ("cit_roofs", kit.cit_roofs, kit.cit_slate),
        ("cit_rock", kit.cit_rock, kit.cit_rock_mat),
        ("cit_land", kit.cit_land, kit.cit_rock_mat),
        ("cit_peaks", kit.cit_peaks, kit.cit_far),
        ("cit_pines", kit.cit_pines, kit.cit_needles),
        ("cit_falls", kit.cit_falls, kit.cit_water),
        ("cit_glow", kit.cit_glow, kit.cit_lit),
    ] {
        out.instance(name)
            .look(Place(Pose::IDENTITY))
            .look(Solid::new(shape, mat));
    }

    // Spray rising where each fall meets the chasm floor.
    for (i, foot) in fall_feet().iter().enumerate() {
        out.instance(&Slot(50, i as u32))
            .look(Place(Pose {
                translation: *foot + Vec3::new(0.0, 0.8, 0.0),
                ..Pose::IDENTITY
            }))
            .look(Emitter3D {
                count: 46,
                start_tick: 0,
                seed: 9100 + i as u32,
                tick_hz: 60.0,
                life: [3.0, 5.5],
                spawn: SpawnShape::Box(Vec3::new(1.4, 0.6, 1.4)),
                velocity: Vec3::new(0.0, 1.3, 0.0),
                velocity_spread: 0.7,
                accel: Vec3::new(0.1, 0.15, 0.0),
                drag: 0.5,
                turbulence: 0.5,
                colour_start: [1.05, 1.0, 0.95, 0.42],
                colour_end: [1.1, 1.05, 1.0, 0.0],
                size: [1.1, 3.8],
                stretch: 1.0,
                shape: ParticleShape::SoftDisc,
                blend: ParticleBlend::Alpha,
                looping: true,
                world_space: true,
                fade_in: true,
            });
    }

    // Torchlight at the gate.
    let g = gate_centre();
    for (i, oz) in [-0.85f32, 0.85].iter().enumerate() {
        let (s, _) = sin_cos(ticks as f32 * 0.21 + i as f32 * 2.0);
        out.instance(&Slot(51, i as u32))
            .look(Place(Pose {
                translation: Vec3::new(g.x - 1.5, RIM_Y + 1.6, g.z + oz),
                ..Pose::IDENTITY
            }))
            .look(Lamp::new([1.0, 0.55, 0.2], 2.6 + 0.4 * s, 4.5));
    }

    // The fires: flame, embers, smoke drifting east, and their light.
    let fires = *out.resource::<CitadelFires>(read);
    for i in 0..fires.count as usize {
        let at = fires.at[i];
        let seed = 7000 + (i as u32) * 13;
        let t = ticks as f32 / 60.0;
        let (s1, _) = sin_cos(t * 13.0 + i as f32 * 1.7);
        let (s2, _) = sin_cos(t * 7.3 + i as f32 * 2.9);
        let place = |y: f32| {
            Place(Pose {
                translation: at + Vec3::new(0.0, y, 0.0),
                ..Pose::IDENTITY
            })
        };
        out.instance(&Slot(52, i as u32))
            .look(place(0.0))
            .look(Emitter3D {
                count: 80,
                start_tick: fires.kindled[i],
                seed,
                tick_hz: 60.0,
                life: [0.45, 1.0],
                spawn: SpawnShape::Box(Vec3::new(0.55, 0.2, 0.55)),
                velocity: Vec3::new(0.15, 1.7, 0.0),
                velocity_spread: 0.45,
                accel: Vec3::new(0.2, 1.0, 0.0),
                drag: 0.6,
                turbulence: 1.0,
                colour_start: [11.0, 4.2, 0.8, 1.0],
                colour_end: [3.2, 0.5, 0.05, 0.0],
                size: [0.34, 0.08],
                stretch: 2.4,
                shape: ParticleShape::Streak,
                blend: ParticleBlend::Additive,
                looping: true,
                world_space: true,
                fade_in: true,
            });
        out.instance(&Slot(53, i as u32))
            .look(place(0.4))
            .look(Emitter3D {
                count: 36,
                start_tick: fires.kindled[i],
                seed: seed + 1,
                tick_hz: 60.0,
                life: [1.6, 3.6],
                spawn: SpawnShape::Box(Vec3::new(0.6, 0.3, 0.6)),
                velocity: Vec3::new(0.7, 2.6, 0.1),
                velocity_spread: 1.1,
                accel: Vec3::new(0.4, 0.25, 0.0),
                drag: 0.35,
                turbulence: 1.4,
                colour_start: [9.0, 3.2, 0.5, 1.0],
                colour_end: [4.0, 0.7, 0.05, 0.0],
                size: [0.03, 0.012],
                stretch: 1.0,
                shape: ParticleShape::Sparkle,
                blend: ParticleBlend::Additive,
                looping: true,
                world_space: true,
                fade_in: true,
            });
        out.instance(&Slot(54, i as u32))
            .look(place(1.0))
            .look(Emitter3D {
                count: 140,
                start_tick: fires.kindled[i],
                seed: seed + 2,
                tick_hz: 60.0,
                life: [7.0, 11.0],
                spawn: SpawnShape::Box(Vec3::new(1.0, 0.6, 1.0)),
                velocity: Vec3::new(0.8, 2.1, -0.2),
                velocity_spread: 0.9,
                accel: Vec3::new(0.32, 0.12, -0.05),
                drag: 0.22,
                turbulence: 0.8,
                colour_start: [0.10, 0.05, 0.03, 1.0],
                colour_end: [0.05, 0.05, 0.055, 0.0],
                size: [1.8, 8.5],
                stretch: 1.0,
                shape: ParticleShape::SoftDisc,
                blend: ParticleBlend::Alpha,
                looping: true,
                world_space: true,
                fade_in: true,
            });
        out.instance(&Slot(55, i as u32))
            .look(place(0.6))
            .look(Lamp::new(
                [1.0, 0.48, 0.14],
                5.5 * (0.82 + 0.1 * s1 + 0.08 * s2),
                8.0,
            ));
    }
}

pub fn post(view: &mut ViewTick, ticks: u64) {
    view.post(AmbientOcclusion::medium());
    view.post(fog(ticks));
    view.post(RadianceCascades {
        intensity: 0.55,
        radius_px: 170.0,
        emissive_boost: 0.7,
        sky_bounce: 0.14,
        falloff: 1.2,
    });
    view.post(Bloom {
        threshold: 1.3,
        intensity: 0.22,
        radius: 2.0,
    });
    view.post(AgxToneMap {
        exposure: -1.05,
        contrast: 1.3,
        saturation: 1.32,
        punch: 0.4,
    });
}
