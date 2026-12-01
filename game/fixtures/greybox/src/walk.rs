//! The player's movement: flat-ground acceleration toward the stick's wish, a
//! brake with none, and a ballistic hop, given to the kinematic walk as each
//! tick's motion.
//!
//! The horizontal velocity moves toward the wish times [`SPEED`] by at most
//! [`ACCEL`] a second while there is a wish, and toward rest by at most
//! [`BRAKE`] with none, so from rest under a held key the speed after `k` ticks
//! is `min(k * ACCEL / HZ, SPEED)`. A press of jump on the ground starts a hop at
//! `sqrt(2 * GRAVITY * JUMP)`; in the air a tick's rise is `vy * dt - g dt^2 / 2`,
//! exact for constant gravity, and `vy` falls by `g * dt`. The walk stops the
//! fall where the ground is and reports the player grounded there.

use crate::{Seeded, HZ, STRIDE};
use exact_game_core::math::{self, Vec3};
use exact_game_core::{Data, Entity, World};
use exact_game_physics_kinematic as kinematic;

/// Top speed on the ground, in metres a second.
pub const SPEED: f32 = 4.0;
/// How fast the speed rises toward a wish, in metres a second squared.
pub const ACCEL: f32 = 12.0;
/// How fast it falls with no wish.
pub const BRAKE: f32 = 20.0;
/// The hop's height, in metres.
pub const JUMP: f32 = 1.2;
/// Downward acceleration, in metres a second squared.
pub const GRAVITY: f32 = 9.81;

/// The player's saved motion: its velocity, whether it is off the ground, and
/// the ground distance carried toward the next footstep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Walker {
    pub velocity: Vec3,
    pub airborne: bool,
    pub stride: f32,
}

/// The horizontal velocity after one tick toward `wish` (at most unit length).
pub fn toward(current: Vec3, wish: Vec3, seeded: Seeded) -> Vec3 {
    let dt = 1.0 / HZ as f32;
    let target = wish * SPEED;
    if wish == Vec3::ZERO && seeded == Seeded::StopsAtOnce {
        return Vec3::ZERO;
    }
    let delta = target - current;
    let distance = delta.length();
    let rate = if wish == Vec3::ZERO { BRAKE } else { ACCEL } * dt;
    if distance <= rate {
        target
    } else {
        current + delta * (rate / distance)
    }
}

/// Walks the player one tick and returns the footsteps its stride completed.
pub fn step(w: &mut World, player: Entity, wish: Vec3, jump: bool, seeded: Seeded) -> u32 {
    let dt = 1.0 / HZ as f32;
    let mut walker = *w.require::<Walker>(player);
    let wish = if wish.length() > 1.0 {
        wish.normalize_or_zero()
    } else {
        wish
    };
    let level = Vec3::new(walker.velocity.x, 0.0, walker.velocity.z);
    let level = toward(level, wish, seeded);
    let mut rise = walker.velocity.y;
    let hops = jump && (!walker.airborne || seeded == Seeded::JumpsInAir);
    if hops {
        rise = math::sqrt(2.0 * GRAVITY * JUMP);
    }
    let falling = walker.airborne || hops;
    let up = if falling {
        rise * dt - 0.5 * GRAVITY * dt * dt
    } else {
        0.0
    };
    if falling {
        rise -= GRAVITY * dt;
    }
    let motion = Vec3::new(level.x * dt, up, level.z * dt);
    let walked = kinematic::walk(w, player, motion);
    let landed = walked.grounded && rise <= 0.0;
    if landed || !falling {
        rise = 0.0;
    }
    walker.velocity = Vec3::new(level.x, rise, level.z);
    // Off the ground: still rising or falling, or walked off what it stood on.
    walker.airborne = if falling { !landed } else { !walked.grounded };
    let mut steps = 0;
    if !walker.airborne {
        let moved = walked.moved;
        walker.stride += math::sqrt(moved.x * moved.x + moved.z * moved.z);
        while walker.stride >= STRIDE {
            walker.stride -= STRIDE;
            steps += 1;
        }
    }
    if *w.require::<Walker>(player) != walker {
        *w.require_mut::<Walker>(player) = walker;
    }
    steps
}
