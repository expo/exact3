//! The garden's picture: lit solids from saved causes, a sun that crosses the day
//! the clock gives, and a camera that follows the gardener or overlooks the garden.
//!
//! - Each plant and fruit is drawn by its own scope, which reruns when it changes.
//!   While growth is drawn smoothly, the scope of a thing still growing reads the
//!   next visible step, so its looks change at most 32 times per growth.
//!   Drawn by stage, a garden at rest redraws nothing.
//! - The gardener's scope draws them and the outline of the plot underfoot.
//! - The sky's scope reads the tick, so it reruns every tick.

use crate::art;
use crate::balance::{self, crop};
use crate::drawn::{shown, Shown};
use crate::farm::Plots;
use crate::garden::{plant_anchor, tile_center, Fruit, Plant, Sky, Weather, MATURE, TILE};
use crate::gardener::{Gardener, Gesture};
use crate::hud::{self, Tended, BARREL};
use crate::look::{self, rgb, v, Held, Part, Piece, CUBE};
use crate::schedule::GardenClock;
use crate::tuning::{Daylight, Framing, Night, Tone};
use exact_game_3d::{Environment, Fill, Fog, Sun};
use exact_game_audio::{BusId, Voice};
use exact_game_core::math::{atan2, sin_cos, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::{Grade, ToneMap, ViewPost};
use exact_game_render_core::Place;

/// Growth is redrawn in this many steps from start to end.
const STEPS: f32 = 32.0;

/// An instance key: the part of an owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
struct PartOf {
    owner: Entity,
    part: u8,
}

/// Declares an instance's place and its look: a model, or a primitive.
fn declare(instance: Instance<'_>, frame: Pose, piece: &Piece) {
    let instance = instance.look(Place(frame.compose(piece.pose())));
    match piece {
        Piece::Model(_, model) => drop(instance.look(model.clone())),
        Piece::Part(part) => drop(instance.look(part.solid())),
    }
}

fn draw(out: &mut Out<'_>, owner: Entity, frame: Pose, pieces: &[Piece]) {
    for (n, piece) in pieces.iter().enumerate() {
        let part = n as u8;
        declare(out.instance(&PartOf { owner, part }), frame, piece);
    }
}

/// A seed's crop pieces, with no stand-in: every crop's, or the second's.
fn unstood(seeded: crate::Seeded, kind: u8, pieces: &mut [Piece]) {
    use crate::Seeded::{CropStandInOff, StandInsOff};
    let off = seeded == StandInsOff || seeded == CropStandInOff && kind == 1;
    for piece in pieces.iter_mut().filter(|_| off) {
        if let Piece::Model(_, look) = piece {
            look.stand_in = None;
        }
    }
}

fn at(p: Vec3) -> Pose {
    Pose {
        translation: p,
        ..Pose::IDENTITY
    }
}

fn grown(read: &Read, since: u64, until: u64, away: u64) -> f32 {
    let Some(span) = until.checked_sub(since).filter(|span| *span > 0) else {
        return 1.0;
    };
    let (mut lo, mut hi) = (0u64, 32);
    while lo < hi {
        let step = (lo + hi).div_ceil(2);
        let offset = step_offset(span, step);
        if read.before(Tick((since + offset).saturating_sub(away))) {
            hi = step - 1;
        } else {
            lo = step;
        }
    }
    lo as f32 / STEPS
}

/// First elapsed tick whose drawn fraction reaches this step.
fn step_offset(span: u64, step: u64) -> u64 {
    // Below this span even the nearest distinct ratio lies outside the float
    // rounding interval of a step. Longer saved spans can round up early.
    if span < 1 << 20 {
        return (span * step).div_ceil(32);
    }
    let level = step as f32 / STEPS;
    let mut low = 0;
    let mut high = span;
    while low < high {
        let elapsed = low + (high - low) / 2;
        if (elapsed as f32 / span as f32) < level {
            low = elapsed + 1;
        } else {
            high = elapsed;
        }
    }
    low
}

/// Where a fruit is drawn: on its plant's art, turned with it, or where the
/// world placed it once its plant is gone.
fn fruit_frame(read: &Read, e: Entity, f: &Fruit) -> Pose {
    let on = read.get::<Plant>(f.plant).map(|p| {
        let frame = look::plant_frame(plant_anchor(p.tile), p.tile);
        at(frame
            .compose(at(look::fruit_offset(f.kind, f.slot)))
            .translation)
    });
    on.or_else(|| read.get::<WorldPose>(e).map(|p| at(p.0.translation)))
        .unwrap_or(Pose::IDENTITY)
}

/// Every look of the picture.
pub fn present(read: &Read, present: &mut Present) {
    present_growth::<false>(read, present, grown);
}

/// Declares the preceding growth step with the correct wake for acceptance checks.
#[cfg(debug_assertions)]
#[doc(hidden)]
pub fn seed_stale_growth(read: &Read, present: &mut Present) {
    present_growth::<false>(read, present, |read, since, until, away| {
        (grown(read, since, until, away) - 1.0 / STEPS).max(0.0)
    });
}

/// Offsets the growth clock used to declare thresholds in a wake acceptance check.
#[cfg(debug_assertions)]
#[doc(hidden)]
pub fn seed_shifted_growth(read: &Read, present: &mut Present, shift: i64) {
    present_growth::<false>(read, present, |read, since, until, away| {
        grown(read, since, until, away.saturating_add_signed(shift))
    });
}

/// The host also publishes each crop's logical row from its picture scope.
pub(crate) fn garden_picture(read: &Read, present: &mut Present) {
    present_growth::<true>(read, present, grown);
}

fn present_growth<const LOGICAL: bool>(
    read: &Read,
    present: &mut Present,
    grow: impl Fn(&Read, u64, u64, u64) -> f32,
) {
    scenery(read, present);
    sky(read, present);
    // A development build's seed; a delivery build reads none.
    let seeded = match cfg!(debug_assertions) {
        true => read.resource::<crate::Rules>().seeded,
        false => crate::Seeded::None,
    };
    // How far a growth from `since` to `until` has come, in its steps, read against the clock.
    let growth = |out: &mut Out<'_>, since, until| {
        grow(read, since, until, out.resource::<GardenClock>(read).away)
    };
    let choices = crate::drawn::choices(read);
    present.each::<Plant>(read, |e, p, out| {
        if LOGICAL {
            out.look(crate::present::PlantLook::from(p));
        }
        // How far through its stage the plant is, of the growth from seed to mature its
        // stages divide in quarters (`Plant::next_stage`); drawn at its stage's size when not smooth.
        let within = if p.stage < MATURE && choices().smooth {
            let grown = growth(out, p.planted, p.planted + p.grow);
            grown * f32::from(MATURE) - f32::from(p.stage)
        } else {
            0.0
        };
        let mut pieces = look::plant(p.kind, p.stage, within, p.watered);
        unstood(seeded, p.kind, &mut pieces);
        let frame = look::plant_frame(plant_anchor(p.tile), p.tile);
        draw(out, e, frame, &pieces);
    });
    present.each::<Fruit>(read, |e, f, out| {
        if LOGICAL {
            out.look(crate::present::FruitLook::from(f));
        }
        let ripened = if !f.ripe && choices().smooth {
            growth(out, f.set_at, f.ripe_at)
        } else {
            0.5
        };
        let size = exact_game_core::math::sqrt(f.weight / crop(f.kind).weight);
        let gate = if f.ripe && f.muts & (balance::GOLD | balance::RAINBOW) == balance::GOLD {
            GardenLight::read(read).gate()
        } else {
            0.0
        };
        let mut piece = look::fruit(f.kind, f.ripe, f.muts, size, ripened, gate);
        unstood(seeded, f.kind, std::slice::from_mut(&mut piece));
        draw(out, e, fruit_frame(read, e, f), &[piece]);
    });
    present.each::<Gardener>(read, |e, g, out| {
        let feet = read.require::<Transform>(e).0.translation;
        let (reach, held) = if g.gesture == Gesture::None {
            (0.0, Held::Nothing)
        } else {
            let t = grow(read, g.began.0, g.began.0 + g.gesture.ticks(), 0);
            let (reach, _) = sin_cos(t * core::f32::consts::PI);
            let held = match g.gesture {
                Gesture::Water | Gesture::Refill => Held::Can,
                Gesture::Feed => Held::Pouch,
                Gesture::Plant => Held::Seed,
                Gesture::Harvest | Gesture::None => Held::Nothing,
            };
            (reach, held)
        };
        let frame = Pose {
            translation: feet,
            rotation: Quat::from_axis_angle(Vec3::Y, g.heading),
            ..Pose::IDENTITY
        };
        let mut pieces = look::gardener(g.stride, g.pace, reach, held);
        let care = hud::care(read, feet);
        if let Some((tile, tended)) = care.plot {
            let colour = match tended {
                Tended::Empty => rgb(80, 220, 230),
                Tended::Growing => rgb(240, 180, 50),
                Tended::Watered => rgb(70, 130, 240),
                Tended::Fed => rgb(170, 90, 220),
                Tended::Ripe => rgb(80, 220, 90),
            };
            // The outline in the gardener's frame: their frame undone, then the plot's edges.
            let undo = Quat::from_axis_angle(Vec3::Y, -g.heading);
            let centre = tile_center(tile) - feet;
            let edges = [
                (0.0, 0.95, 2.0, 0.1),
                (0.0, -0.95, 2.0, 0.1),
                (0.95, 0.0, 0.1, 2.0),
                (-0.95, 0.0, 0.1, 2.0),
            ];
            for (dx, dz, sx, sz) in edges {
                let at = undo.rotate(centre + v(dx, 0.02, dz));
                let mut edge = Part::scenery(CUBE, colour).at(at, v(sx, 0.04, sz));
                edge.pose.rotation = undo;
                edge.glow = 0.8;
                pieces.push(Piece::Part(edge));
            }
        }
        draw(out, e, frame, &pieces);
    });
}

/// The stall, west of the plots, facing them.
const STALL: Vec3 = v(-5.0, 0.0, -3.0);

/// The trees around the meadow, outside the fence: the mature tree, the side
/// (north, west, east), how far along it, metres out and the scale.
const ORCHARD: [(u8, u8, f32, f32, f32); 12] = [
    (7, 0, 0.05, 6.0, 2.3),
    (12, 0, 0.3, 9.0, 2.6),
    (7, 0, 0.55, 5.5, 2.1),
    (9, 0, 0.75, 8.0, 1.9),
    (12, 0, 0.95, 7.0, 2.4),
    (7, 1, 0.85, 6.5, 2.2),
    (9, 1, 0.6, 11.0, 2.0),
    (12, 1, 0.0, 12.0, 2.5),
    (7, 1, 0.25, 7.0, 2.0),
    (7, 2, 0.2, 7.0, 2.3),
    (12, 2, 0.65, 9.0, 2.6),
    (9, 2, 0.95, 6.0, 1.8),
];

/// A hash of `i` and `k` as a fraction: where scenery is scattered.
fn scatter(i: u32, k: u32) -> f32 {
    (i.wrapping_mul(2_654_435_761)
        .wrapping_add(k.wrapping_mul(40_503))
        >> 8) as f32
        / 16_777_216.0
}

/// The fence at the bounds the gardener walks within, a post every two metres
/// with a rail between, and a lantern every fourth post hung over the garden;
/// tufts of grass and flowers and patches of long grass outside it.
fn fence(span: f32, light: Option<[f32; 3]>, pieces: &mut Vec<Piece>) {
    let posts = (span as u32).max(1);
    let model = |m, at, yaw| Piece::model(m, at, yaw, Vec3::ONE);
    for side in 0..4u32 {
        let turn = side as f32 * core::f32::consts::FRAC_PI_2;
        let (sin, cos) = sin_cos(turn);
        let (along, out_of) = (v(cos, 0.0, sin), v(-sin, 0.0, cos) * span);
        for n in 0..posts {
            let t = -1.0 + 2.0 * n as f32 / posts as f32;
            let post = out_of + along * (t * span);
            pieces.push(model(art::FENCE_POST, post, 0.0));
            pieces.push(model(art::FENCE_RAIL, post + along, -turn));
            if n % 4 == 2 {
                let facing = core::f32::consts::FRAC_PI_2 - turn;
                let mut lantern = model(art::LANTERN, post, facing);
                if let (Piece::Model(_, glass), Some(emission)) = (&mut lantern, light) {
                    glass.material = 0;
                    glass.emissive = Some(emission);
                }
                pieces.push(lantern);
            }
        }
        for n in 0..posts {
            let i = side * posts + n;
            let t = -1.0 + 2.0 * (n as f32 + scatter(i, 1)) / posts as f32;
            let at = out_of * (1.0 + (1.0 + scatter(i, 2) * 8.0) / span) + along * (t * span);
            let tuft = [art::TUFT_0, art::TUFT_1, art::TUFT_2, art::TUFT_3][(i % 4) as usize];
            let scale = Vec3::splat(0.8 + scatter(i, 3) * 0.7);
            let yaw = scatter(i, 4) * core::f32::consts::TAU;
            pieces.push(Piece::model(tuft, at, yaw, scale));
        }
        for n in 0..(posts / 5).max(1) {
            let t = -1.0 + 2.0 * (n as f32 + 0.5) / (posts / 5).max(1) as f32;
            let at = out_of * (1.0 + 9.0 / span) + along * (t * span) - v(0.0, 0.02, 0.0);
            let grass = [art::GRASS_0, art::GRASS_1][((side + n) % 2) as usize];
            pieces.push(model(grass, at, -turn));
        }
    }
}

/// Draws the scenery at the current garden size and lantern brightness step.
pub fn scenery(read: &Read, present: &mut Present) {
    present.global(|out| {
        let lighting = GardenLight::read(read);
        let size = lighting.size;
        let span = f32::from(size) * TILE;
        let half = (f32::from(size) - 1.0) * TILE / 2.0;
        let middle = v(half, 0.0, -half);
        let slab = rgb(110, 78, 50);
        let meadow = ((4.0 * span + 80.0) / 600.0).max(1.0);
        let (ground, barrel) = (middle - v(0.0, 0.06, 0.0), BARREL + v(0.0, 0.45, 0.0));
        let mut pieces = vec![
            Piece::model(art::MEADOW, ground, 0.0, v(meadow, 1.0, meadow)),
            Piece::Part(
                Part::scenery(CUBE, slab).at(middle - v(0.0, 0.05, 0.0), v(span, 0.1, span)),
            ),
            Piece::model(art::BARREL, barrel, 0.0, v(0.7, 0.9, 0.7)),
        ];
        // The stall faces the plots; its keeper stands behind the counter.
        let facing = core::f32::consts::FRAC_PI_2;
        pieces.push(Piece::model(art::STALL, STALL, facing, Vec3::ONE));
        let turn = Quat::from_axis_angle(Vec3::Y, facing);
        let keeper = Pose {
            translation: STALL + turn.rotate(v(-0.4, 0.0, -0.62)),
            rotation: turn,
            ..Pose::IDENTITY
        };
        for piece in look::keeper() {
            let pose = keeper.compose(piece.pose());
            let Piece::Model(_, model) = piece else {
                continue;
            };
            pieces.push(Piece::Model(pose, model));
        }
        // Stepping stones from the stall to the plots.
        for (n, path) in [art::PATH_0, art::PATH_1, art::PATH_2]
            .into_iter()
            .enumerate()
        {
            let at = STALL + v(1.8 + 1.1 * n as f32, 0.01, 0.4 * n as f32);
            pieces.push(Piece::model(path, at, n as f32, Vec3::ONE));
        }
        let light = (lighting.step > 0).then(|| {
            let night = out.look_row::<Night>("night");
            night
                .lantern_colour
                .map(|c| c * night.lantern_strength * lighting.gate())
        });
        fence(span, light, &mut pieces);
        let (x0, x1, z0, z1) = (-span, span, -span, span);
        for (n, &(kind, side, t, out_of, scale)) in ORCHARD.iter().enumerate() {
            let at = match side {
                0 => v(x0 + t * (x1 - x0), 0.0, z0 - out_of),
                1 => v(x0 - out_of, 0.0, z1 - t * (z1 - z0)),
                _ => v(x1 + out_of, 0.0, z1 - t * (z1 - z0)),
            };
            let (tree, yaw) = (art::PLANTS[usize::from(kind)][4], n as f32 * 1.7);
            let top = at + v(0.0, look::MOUND_TOP * scale, 0.0);
            pieces.push(Piece::model(look::mound(kind), at, yaw, Vec3::splat(scale)));
            pieces.push(Piece::model(tree, top, yaw, Vec3::splat(scale)));
        }
        for (n, piece) in pieces.iter().enumerate() {
            declare(out.instance(&(n as u32)), Pose::IDENTITY, piece);
        }
    });
}

/// The time of day as the clock's look gives it, a fraction of a day from sunrise.
fn day(now: u64) -> f32 {
    let day = balance::seconds(balance::DAY_S);
    ((now % day + day / 12) % day) as f32 / day as f32
}

/// The part of the clock, weather and garden extent that scenery draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GardenLight {
    size: u16,
    step: u8,
}

impl Rebuild for GardenLight {
    const READS: &'static [u64] = &[Weather::ID, GardenClock::ID, Gardener::ID, Plots::ID];
    fn rebuild(w: &mut World, _: Cleared<'_>) {
        Self::update(w, 0);
    }
}

fn sun_position(now: u64) -> (f32, f32, f32) {
    let d = (day(now) * 3600.0).floor() / 3600.0;
    let (sin, cos) = sin_cos(d * core::f32::consts::TAU);
    (sin, cos, (sin.max(0.0) * 4.0).min(1.0))
}

impl GardenLight {
    pub(crate) fn update(w: &mut World, tick_offset: u64) {
        let now = crate::schedule::now(w) + tick_offset;
        let dark = if w.resource::<Weather>().sky == Sky::Storm {
            1.0
        } else {
            1.0 - sun_position(now).2
        };
        let next = Self {
            size: w.resource::<Plots>().size,
            step: (dark * 4.0).round() as u8,
        };
        let owner = w
            .query::<&Gardener>()
            .iter()
            .next()
            .expect("the garden has a gardener")
            .0;
        if w.get::<Self>(owner).is_none_or(|held| *held != next) {
            w.insert(owner, next);
        }
    }

    fn read(read: &Read) -> Self {
        *read
            .query::<&Self>()
            .iter()
            .next()
            .expect("the gardener carries the light step")
            .1
    }

    fn gate(self) -> f32 {
        f32::from(self.step) * 0.25
    }
}

fn sky(read: &Read, present: &mut Present) {
    present.global(|out| {
        let now = read.tick().0 + out.resource::<GardenClock>(read).away;
        let sky = out.resource::<Weather>(read).sky;
        let key = match sky {
            Sky::Clear => "clear",
            Sky::Rain => "rain",
            Sky::Snow => "snow",
            Sky::Storm => "storm",
        };
        let light = out.look_row::<Daylight>(key);
        let night = out.look_row::<Night>("night");
        let (sin, cos, daylight) = sun_position(now);
        let overcast = 1.0 - light.cloud_cover;
        let towards_sun = Vec3::new(cos, sin, 0.35);
        let between = |a: [f32; 3], b: [f32; 3]| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * daylight);
        let sun = if sin > night.begins_below_horizon {
            Sun::new(-towards_sun, light.sun_strength * daylight + 0.01)
                .colour(between(light.sun_horizon, light.sun_noon))
                .shadows(light.sun_shadows)
        } else {
            Sun::new(Vec3::new(cos, sin, -0.35), night.moon_strength)
                .colour(night.moon_colour)
                .shadows(light.sun_shadows)
        };
        out.instance("sun").look(sun);
        // Rain, snow and storms are heard while they last.
        if sky != Sky::Clear {
            let gain = if sky == Sky::Storm { 0.2 } else { 0.1 };
            out.instance("weather").look(
                Voice::new(crate::host::RAIN)
                    .bus(BusId::named("effects"))
                    .gain(gain),
            );
        }
        out.instance("fill").look(Fill {
            colour: light.fill_colour,
            ..Fill::new(
                Vec3::new(
                    light.fill_direction[0],
                    light.fill_direction[1],
                    light.fill_direction[2],
                ),
                light.fill_night + (light.fill_day - light.fill_night) * daylight,
            )
        });
        let k = 0.04 + 0.86 * daylight * (0.5 + 0.5 * overcast);
        let blend = |clear: [f32; 3], cloud: f32| {
            clear.map(|c| (c * (1.0 - light.cloud_cover) + cloud * light.cloud_cover) * k)
        };
        out.instance("sky").look(Environment {
            zenith: blend(light.sky_zenith, light.sky_grey[0]),
            horizon: blend(light.sky_horizon, light.sky_grey[1]),
            ground: blend(light.sky_ground, light.sky_grey[2]),
            sun_disc: if sin > 0.0 { light.sun_disc } else { 0.0 },
            ambient: light.ambient,
            fog: Fog {
                density: light.fog_density,
                falloff: light.fog_falloff,
                base: light.fog_base,
            },
        });
    });
}

/// The camera's pose: behind and above the gardener, or over the whole garden
/// while the overview is chosen; and where the gardener stands.
pub fn camera(read: &Read, view: &ViewTick<'_>) -> (Pose, Vec3, Framing) {
    let Shown { overview, .. } = shown(read);
    let framing = view.look_row::<Framing>(if overview { "overview" } else { "garden" });
    let mut target = None;
    read.query::<(&Gardener, &Transform)>()
        .for_each(|(_, t)| target = Some(t.0.translation));
    let feet = target.unwrap_or(Vec3::ZERO);
    let size = f32::from(read.resource::<Plots>().size);
    let (eye, aim) = if overview {
        let middle = v((size - 1.0) * TILE / 2.0, 0.0, -(size - 1.0) * TILE / 2.0);
        let reach = size * TILE + 4.0;
        (
            middle
                + v(
                    0.0,
                    reach * framing.eye_height,
                    reach * framing.eye_distance,
                ),
            middle + v(0.0, framing.look_height, 0.0),
        )
    } else {
        (
            feet + v(0.0, framing.eye_height, framing.eye_distance),
            feet + v(0.0, framing.look_height, 0.0),
        )
    };
    let to = aim - eye;
    let pitch = atan2(to.y, Vec3::new(to.x, 0.0, to.z).length());
    let pose = Pose {
        translation: eye,
        rotation: Quat::from_axis_angle(Vec3::X, pitch),
        ..Pose::IDENTITY
    };
    (pose, feet, framing)
}

/// The view both hosts draw: the camera, exposed and tone-mapped.
pub fn view(read: &Read, view: &mut ViewTick) {
    let (pose, _, framing) = camera(read, view);
    let tone = view.look_row::<Tone>("default");
    view.camera(Camera::new(
        pose,
        Lens::perspective(framing.lens_angle, framing.near_plane),
    ));
    view.post(tone.bloom);
    view.post(Grade {
        exposure: tone.exposure,
        contrast: tone.contrast,
        saturation: tone.saturation,
        lift: tone.lift,
        gain: tone.gain,
    });
    view.post(ToneMap { curve: tone.curve });
}

#[cfg(all(test, debug_assertions))]
mod growth_offsets {
    use super::step_offset;

    fn first_mismatch(offset: impl Fn(u64, u64) -> u64) -> Option<(u64, u64, u64)> {
        let spans = (1..=512).chain(
            [1 << 20, 1 << 24, 1 << 27]
                .into_iter()
                .flat_map(|cut| cut - 8..=cut + 8),
        );
        for span in spans {
            let drawn = |tick: u64| (tick as f32 / span as f32 * 32.0).floor() as u64;
            for step in 1..=32 {
                let at = offset(span, step);
                if drawn(at - 1) >= step || drawn(at) < step {
                    return Some((span, step, at));
                }
            }
        }
        None
    }

    #[test]
    fn each_offset_is_the_first_tick_of_the_float_step() {
        assert_eq!(first_mismatch(step_offset), None);
        let integer = first_mismatch(|span, step| (span * step).div_ceil(32));
        assert!(integer.is_some(), "integer rounding passed every long span");
    }
}
