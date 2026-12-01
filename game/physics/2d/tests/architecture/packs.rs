//! A pinned trace of planar packs (LLP 1188 D3): four columns of a box and a piece
//! on it, each column on a slab of its own, since rows that share a body never share
//! a batch. Each batch then holds four contact rows, which the lanes refresh
//! together. The upper pieces are a box, a plate thinner than the slop, a swept disc
//! and a swept box, so one pack carries a thin lane, a rounded lane with one point
//! and resting swept lanes, each with its own contact band.
use super::common::*;
use exact_game_data::Hasher;

/// The columns slide to rest and fall asleep within the trace.
pub const TICKS: u32 = 60;

fn place(w: &mut World, k: usize, upper: bool, friction: f32) {
    let f = k as f32;
    let below = [0.75 + 0.125 * f, 0.25 + 0.0625 * f];
    let (shape, height, inv_mass) = if upper {
        let (shape, height) = [
            (block(0.25, 0.25), 0.25),
            (block(0.5, 0.001), 0.001),
            (circle(0.25), 0.25),
            (block(0.4375, 0.25), 0.25),
        ][k];
        (shape, 2. * below[1] + height, [2., 1., 4., 0.5][k])
    } else {
        (block(below[0], below[1]), below[1], [1., 0.5, 2., 0.25][k])
    };
    let e = body(w, 6. * f, height, MotionKind::DYNAMIC, shape);
    select_sweep(w, e, upper && k >= 2);
    w.insert(
        e,
        Material {
            friction: friction * [1., 1.5, 2., 0.75][k],
            restitution: 0.,
        },
    );
    set(
        w,
        e,
        MassProps2D {
            inv_mass,
            inv_inertia: (6. - f) * inv_mass,
            ..Default::default()
        },
    );
    velocity(w, e, 1.5 - 0.75 * f, 0.);
}

/// The digest of every tick's hash over `columns` columns whose materials scale
/// `friction`. `each` is given the world before the first tick, as tick 0, and
/// after every tick.
pub fn trace(columns: usize, friction: f32, mut each: impl FnMut(u32, &mut World)) -> u64 {
    let mut sim = scene();
    sim.edit(|w| {
        for k in 0..columns {
            body(w, 6. * k as f32, -0.5, MotionKind::STATIC, block(2.5, 0.5));
            place(w, k, false, friction);
            place(w, k, true, friction);
        }
        each(0, w);
    });
    let mut digest = Hasher::new();
    for tick in 1..=TICKS {
        sim.step(1);
        sim.edit(|w| each(tick, w));
        digest.bytes(&sim.hash().to_le_bytes());
    }
    digest.finish()
}

pub fn digest() -> u64 {
    trace(4, 0.5, |_, _| {})
}
