//! The gardener: walking on the garden's plane and jumping, the way they face, and
//! the gesture of their last action. Each is written only when it changes, so a
//! gardener standing still costs a tick nothing.

use crate::balance::HZ;
use crate::farm::{gardener_entity, Plots};
use crate::garden::TILE;
use crate::Seeded;
use exact_game_core::data::refusal::clamp_f32;
use exact_game_core::math::{atan2, round, sin_cos, sqrt, Vec3};
use exact_game_core::{Data, Scratch, Tick, Transform, World};

/// The walk: metres a second at most, and the metres a second squared it speeds up
/// by while a way is held and slows by once none is, arriving at its speed exactly.
pub const SPEED: f32 = 4.0;
pub const ACCEL: f32 = 12.0;
pub const BRAKE: f32 = 20.0;
/// Radians a second the gardener turns.
pub const TURN: f32 = 14.0;
/// The jump: its height in metres, the gravity that brings it down in metres a
/// second squared, and the height the gardener stands at.
pub const JUMP: f32 = 1.2;
pub const GRAVITY: f32 = 9.81;
pub const GROUND: f32 = 0.0;

/// What the gardener is doing with their hands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Gesture {
    #[default]
    None,
    Plant,
    Water,
    Harvest,
    Feed,
    Refill,
}

impl Gesture {
    /// How long a gesture lasts: 0.8 s for a harvest and 0.65 s for the rest. It
    /// is over on the first tick at least that long after it began: the ticks are
    /// the milliseconds' ticks, rounded up.
    pub fn ticks(self) -> u64 {
        let ms = match self {
            Gesture::Harvest => 800,
            _ => 650,
        };
        (ms * u64::from(HZ)).div_ceil(1000)
    }
}

/// The gardener's velocity in metres a second, their facing (radians about +y,
/// zero facing +z), their stride's phase and how fast they walked last tick as a
/// fraction of [`SPEED`], and their gesture: what, since when, toward where.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Gardener {
    pub velocity: Vec3,
    pub heading: f32,
    pub stride: f32,
    pub pace: f32,
    pub gesture: Gesture,
    pub began: Tick,
    pub target: Vec3,
}

impl Gardener {
    pub fn new() -> Self {
        Gardener {
            velocity: Vec3::ZERO,
            heading: 0.0,
            stride: 0.0,
            pace: 0.0,
            gesture: Gesture::None,
            began: Tick(0),
            target: Vec3::ZERO,
        }
    }
}

impl Default for Gardener {
    fn default() -> Self {
        Gardener::new()
    }
}

/// Where the gardener stands.
pub fn position(w: &World) -> Vec3 {
    w.require::<Transform>(gardener_entity(w)).0.translation
}

/// The plot under a point, if it is inside the garden.
pub fn tile_at(plots: &Plots, p: Vec3) -> Option<[u16; 2]> {
    let (x, z) = (round(p.x / TILE), round(-p.z / TILE));
    let size = f32::from(plots.size);
    (x >= 0.0 && z >= 0.0 && x < size && z < size).then_some([x as u16, z as u16])
}

/// The plot under the gardener.
pub fn tile(w: &World) -> Option<[u16; 2]> {
    tile_at(&w.resource::<Plots>(), position(w))
}

/// Starts a gesture toward a point.
pub fn gesture(w: &World, gesture: Gesture, target: Vec3) {
    let e = gardener_entity(w);
    let tick = w.tick();
    let mut g = w.require_mut::<Gardener>(e);
    g.gesture = gesture;
    g.began = tick;
    g.target = target;
}

/// A stride kept where no save holds it: a seeded failure that a save and load refuses.
#[derive(Default)]
pub struct KeptStride(pub Option<f32>);

impl Scratch for KeptStride {
    fn clear(&mut self) {}
}

fn turn_toward(heading: f32, direction: Vec3, dt: f32) -> f32 {
    if direction.x * direction.x + direction.z * direction.z <= 1e-5 {
        return heading;
    }
    let goal = atan2(direction.x, direction.z);
    let (sin, cos) = sin_cos(goal - heading);
    let step = TURN * dt;
    heading + clamp_f32(atan2(sin, cos), -step, step)
}

/// The planar velocity after a tick toward `wish` (at most unit length): it moves
/// toward `wish × SPEED` by [`ACCEL`] a second while a way is held and by [`BRAKE`]
/// once none is, and takes that velocity exactly once it is within the step.
fn planar(velocity: Vec3, wish: Vec3, dt: f32) -> Vec3 {
    let target = wish * SPEED;
    let current = Vec3::new(velocity.x, 0.0, velocity.z);
    let delta = target - current;
    let distance = delta.length();
    let step = if wish == Vec3::ZERO { BRAKE } else { ACCEL } * dt;
    if distance <= step {
        target
    } else {
        current + delta * (step / distance)
    }
}

/// Moves a pose by a tick of `velocity`, which it updates: the planar velocity
/// carries it across, and a jump pressed on the ground rises at `√(2 g h)` and falls
/// under gravity, each tick moving by `v dt − g dt²/2`, to land on the ground.
/// The garden's bounds stop it, and stop the velocity that pushes past them.
fn step(at: Vec3, velocity: &mut Vec3, jump: bool, span: f32, dt: f32) -> Vec3 {
    let mut to = at;
    let grounded = to.y <= GROUND && velocity.y <= 0.0;
    to.y = to.y.max(GROUND);
    if grounded {
        velocity.y = 0.0;
    }
    let jumped = grounded && jump;
    if jumped {
        velocity.y = sqrt(2.0 * GRAVITY * JUMP);
    }
    to.x += velocity.x * dt;
    to.z += velocity.z * dt;
    if !grounded || jumped {
        to.y += velocity.y * dt - 0.5 * GRAVITY * dt * dt;
        velocity.y -= GRAVITY * dt;
        if to.y <= GROUND {
            to.y = GROUND;
            velocity.y = 0.0;
        }
    }
    to.x = clamp_f32(to.x, -span, span);
    to.z = clamp_f32(to.z, -span, span);
    if (to.x == -span && velocity.x < 0.0) || (to.x == span && velocity.x > 0.0) {
        velocity.x = 0.0;
    }
    if (to.z == -span && velocity.z < 0.0) || (to.z == span && velocity.z > 0.0) {
        velocity.z = 0.0;
    }
    to
}

/// Walks the gardener by this tick's axis and jumps them if `jump` was pressed,
/// within the garden's bounds, and turns them toward where they walk or, while
/// they gesture, toward what they tend.
pub fn walk(w: &mut World, seeded: Seeded, axis: [f32; 2], jump: bool) {
    let e = gardener_entity(w);
    let dt = w.dt();
    let mut g = *w.require::<Gardener>(e);
    let start = w.require::<Transform>(e).0.translation;
    let mut wish = Vec3::new(axis[0], 0.0, -axis[1]);
    let length = wish.length();
    if length > 1.0 {
        wish = wish / length;
    }
    let planar = planar(g.velocity, wish, dt);
    g.velocity = Vec3::new(planar.x, g.velocity.y, planar.z);
    let span = f32::from(w.resource::<Plots>().size) * TILE;
    let to = step(start, &mut g.velocity, jump, span, dt);
    let moved = Vec3::new(to.x - start.x, 0.0, to.z - start.z);
    let distance = moved.length();
    if g.gesture != Gesture::None && w.tick().0 >= g.began.0 + g.gesture.ticks() {
        g.gesture = Gesture::None;
    }
    let toward = if g.gesture != Gesture::None {
        g.target - to
    } else {
        moved
    };
    g.heading = turn_toward(g.heading, toward, dt);
    g.pace = (distance / (dt * SPEED)).min(1.0);
    if distance > 0.0 {
        let stride = if seeded == Seeded::StrideNotSaved {
            w.with_scratch::<KeptStride, _>(|_, kept| *kept.0.get_or_insert(0.0))
        } else {
            g.stride
        };
        g.stride = (stride + distance * 3.5) % core::f32::consts::TAU;
        if seeded == Seeded::StrideNotSaved {
            let next = g.stride;
            w.with_scratch::<KeptStride, _>(|_, kept| kept.0 = Some(next));
        }
    }
    if *w.require::<Gardener>(e) != g {
        *w.require_mut::<Gardener>(e) = g;
    }
    if to != start {
        w.require_mut::<Transform>(e).0.translation = to;
    }
}
