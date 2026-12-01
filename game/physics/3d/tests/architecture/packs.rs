//! A pinned trace of complete packs (LLP 1188 D3): four columns of two boxes, each
//! column on a slab of its own, since rows that share a body never share a batch.
//! Each batch then holds four contact rows of four points in one order, every row
//! with friction and none swept, so the lanes prepare, warm and solve the pack whole.
//! The columns differ in size, mass, inertia, friction, turn and motion, so no two
//! lanes carry the same terms.
use super::common::*;
use exact_game_data::Hasher;
use exact_game_math::Quat;

/// The columns slide to rest and fall asleep within the trace.
pub const TICKS: u32 = 60;

fn place(w: &mut World, k: usize, upper: bool, friction: f32) {
    let f = k as f32;
    let below = Vec3::new(0.75 + 0.125 * f, 0.25 + 0.0625 * f, 0.75 - 0.0625 * f);
    let (half, y, turn, inv_mass) = if upper {
        let half = Vec3::new(0.25 + 0.0625 * f, 0.25, 0.5 - 0.0625 * f);
        (half, 2. * below.y + half.y, -0.25 * f, [2., 1., 4., 0.5][k])
    } else {
        (below, below.y, 0.25 + 0.5 * f, [1., 0.5, 2., 0.25][k])
    };
    let e = body(w, 6. * f, y, MotionKind::DYNAMIC, Shape::Box { half });
    let mut pose = w.require::<Transform>(e).0;
    pose.rotation = Quat::from_axis_angle(Vec3::Y, turn);
    w.insert(e, Transform(pose));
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
        MassProps3D {
            inv_mass,
            inv_inertia: [6., 5., 4., 0.25 * f, -0.125 * f, 0.5 * f].map(|i| i * inv_mass),
            ..Default::default()
        },
    );
    set(
        w,
        e,
        Velocity3D {
            linear: [1.5 - 0.5 * f, 0., 0.5 * f - 0.75],
            angular: [0., if upper { 0.5 * f - 1. } else { 0.5 - 0.25 * f }, 0.],
            ..Default::default()
        },
    );
}

/// The digest of every tick's hash over `columns` columns whose materials scale
/// `friction`. `each` is given the world before the first tick, as tick 0, and
/// after every tick.
pub fn trace(columns: usize, friction: f32, mut each: impl FnMut(u32, &mut World)) -> u64 {
    let mut sim = scene();
    sim.edit(|w| {
        for k in 0..columns {
            let slab = Vec3::new(2.5, 0.5, 2.5);
            body(
                w,
                6. * k as f32,
                -0.5,
                MotionKind::STATIC,
                Shape::Box { half: slab },
            );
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
