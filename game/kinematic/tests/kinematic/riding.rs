//! Ground that carries (LLP 1183.008.010 H4): a character standing on a
//! platform that moves one unit across moves one unit, and one that rises half
//! a unit lifts it half a unit, while one standing beside it on the floor does
//! not move; at rest on ground that stays, a walk writes nothing; where it
//! stood survives a rollback, a load and a fork, so the platform's next move
//! carries it there too; and all of it holds of a platform scaled by 2^-60,
//! whose scales' product is no `f32`.

#[cfg(debug_assertions)]
use super::refused;
use super::{inject, registration, text, Check};
use exact_game_collide::{Collider, Shape};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_physics_kinematic::{touching, walk, Character, Limits, Riding, Seed};

/// A budget, with ground that carries.
pub struct Riders;
impl Limits for Riders {
    const PAIRS: usize = 64;
    const RIDING: bool = true;
}

pub struct Platform;

fn at(x: f32, y: f32) -> Transform {
    Transform(Pose {
        translation: Vec3::new(x, y, 0.0),
        ..Pose::IDENTITY
    })
}

/// The scale a tiny platform is placed at, and its box's half extents at it.
const TINY: f32 = 1.0 / 1_152_921_504_606_846_976.0;

/// A floor whose top is at zero, a platform a unit across whose top is at one
/// and a half, a character above the platform and one above the floor beside
/// it. Where the argument says so, the platform is scaled by [`TINY`] and its
/// box made as much larger, so it is where it was.
impl Game for Platform {
    type Args = bool;
    fn registration() -> Registration {
        registration::<Riders>()
    }
    fn setup(w: &mut World, tiny: &bool) {
        touching::begin(w);
        let floor = Collider::new(Shape::Box {
            half: Vec3::new(20.0, 0.5, 20.0),
        });
        w.spawn((at(0.0, -0.5), floor));
        let k = if *tiny { TINY } else { 1.0 };
        let platform = Collider::new(Shape::Box {
            half: Vec3::new(1.0, 0.25, 1.0) * (1.0 / k),
        });
        let mut pose = at(0.0, 1.25);
        pose.0.scale = Vec3::splat(k);
        w.spawn((pose, platform));
        w.spawn((at(0.0, 2.6), Character::new(0.5, 2.0)));
        w.spawn((at(5.0, 1.1), Character::new(0.5, 2.0)));
    }
    fn tick(_: &mut World, _: &Input, _: &bool) {}
}

const PLATFORM: Entity = Entity {
    index: 1,
    generation: 0,
};
const ON: Entity = Entity {
    index: 2,
    generation: 0,
};
const BESIDE: Entity = Entity {
    index: 3,
    generation: 0,
};
const FALL: Vec3 = Vec3::new(0.0, -0.1, 0.0);

fn x(w: &World, who: Entity) -> Vec3 {
    w.require::<Transform>(who).0.translation
}

/// Moves the platform by `by`, as a game does before it walks, then walks both
/// characters with a fall; gives how far each moved.
fn ride(w: &mut World, by: Vec3) -> (Vec3, Vec3) {
    let (on, beside) = (x(w, ON), x(w, BESIDE));
    w.require_mut::<Transform>(PLATFORM).0.translation += by;
    walk(w, ON, FALL);
    walk(w, BESIDE, FALL);
    (x(w, ON) - on, x(w, BESIDE) - beside)
}

/// What the platform's move did to each, against what it must do.
fn carried(sim: &mut Sim, by: Vec3, when: &str) -> Check {
    let (on, beside) = sim.edit(|w| ride(w, by));
    ensure!(
        (on - by).length() < 1e-5 && beside == Vec3::ZERO,
        "{when}: the platform moved {by:?}; the one on it was carried {on:?} and the one \
         beside it {beside:?}"
    );
    Ok(())
}

fn platform(tiny: bool, seeds: &[Seed]) -> Check {
    let mut sim = Sim::new::<Platform>(tiny, 1, Identity::default()).map_err(text)?;
    inject(&mut sim, seeds, &[]);
    let (stood, rest) = sim.edit(|w| {
        for _ in 0..20 {
            walk(w, ON, FALL);
            walk(w, BESIDE, FALL);
        }
        let stood = w.get::<Riding>(ON).map(|r| (r.ground, *r));
        (stood, ride(w, Vec3::ZERO))
    });
    ensure!(
        stood.is_some_and(|(g, _)| g == PLATFORM) && rest == (Vec3::ZERO, Vec3::ZERO),
        "standing on the platform (tiny: {tiny}) it rides {stood:?}, and at rest the two \
         moved {rest:?}"
    );
    let checkpoint = sim.checkpoint();
    carried(&mut sim, Vec3::new(1.0, 0.0, 0.0), "across")?;
    carried(&mut sim, Vec3::new(0.0, 0.5, 0.0), "up")?;
    sim.restore(&checkpoint).map_err(text)?;
    carried(&mut sim, Vec3::new(-1.0, 0.0, 0.0), "after a rollback")?;
    let mut loaded = Sim::load::<Platform>(&sim.save()).map_err(text)?;
    inject(&mut loaded, seeds, &[]);
    carried(&mut loaded, Vec3::new(0.0, 0.0, 1.0), "after a load")?;
    let budget = ForkBudget {
        ticks: 20,
        bytes: 1 << 20,
    };
    let mut fork = loaded.fork(budget).map_err(text)?;
    carried(&mut fork, Vec3::new(1.0, 0.0, 0.0), "in a fork")
}

#[test]
fn a_character_on_a_platform_that_moves_one_unit_moves_one_unit() {
    platform(false, &[]).unwrap();
}

#[test]
fn a_platform_whose_scales_multiply_to_zero_still_carries() {
    platform(true, &[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_carry_applied_twice_is_refused() {
    refused(
        platform(false, &[Seed::CarriedTwice]),
        "the one on it was carried",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_place_kept_only_where_the_scales_multiply_to_more_than_zero_is_refused() {
    refused(platform(true, &[Seed::ScaleProduct]), "it rides None");
}

/// The platform turns between standing and carrying. Read the rider's saved
/// local point before and after, then equalize the hierarchy before hashing.
fn turning_ride(rotation: [Quat; 2], child: bool, raw: bool) -> (Vec3, Vec3, u64) {
    let mut sim = Sim::new::<Platform>(false, 1, Identity::default()).unwrap();
    #[cfg(debug_assertions)]
    if raw {
        sim.inject_hier(HierFault::CopyAsGiven);
    }
    let _ = raw;
    sim.edit(|w| {
        let parent = w.spawn(Transform(Pose::IDENTITY));
        if child {
            w.set_parent(PLATFORM, Some(parent)).unwrap();
        }
        w.require_mut::<Transform>(PLATFORM).0.translation.z = -0.0;
        w.require_mut::<Transform>(ON).0.translation.x = 0.375;
        w.require_mut::<Transform>(PLATFORM).0.rotation = rotation[0];
        for _ in 0..20 {
            walk(w, ON, FALL);
        }
    });
    let local = sim.world().require::<Riding>(ON).local;
    sim.edit(|w| {
        w.require_mut::<Transform>(PLATFORM).0.rotation = rotation[1];
        walk(w, ON, FALL);
        w.set_parent(PLATFORM, None).unwrap();
    });
    let at = sim.world().require::<Transform>(ON).0.translation;
    (local, at, sim.hash())
}

#[test]
fn a_turning_platform_saves_and_carries_from_the_admitted_frame() {
    for q in [
        Quat::default(),
        Quat {
            y: 1.0,
            w: 1.75,
            ..Quat::default()
        },
        Quat::IDENTITY,
    ] {
        for motion in [[q, Quat::IDENTITY], [Quat::IDENTITY, q]] {
            assert_eq!(
                turning_ride(motion, false, false),
                turning_ride(motion, true, false)
            );
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_raw_ground_frame_moves_the_rider_and_hash() {
    let q = Quat {
        y: 1.0,
        w: 1.75,
        ..Quat::default()
    };
    let kept = [q, Quat::IDENTITY];
    assert_ne!(
        turning_ride(kept, false, true).0,
        turning_ride(kept, true, false).0
    );
    let carried = [Quat::IDENTITY, q];
    assert_ne!(
        turning_ride(carried, false, true).1,
        turning_ride(carried, true, false).1
    );
}
