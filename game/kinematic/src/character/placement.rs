//! A body's upright placement as seen by the narrow-phase sweep.
use super::*;
use exact_game_core::{Game, Identity, Input, Registration, Sim};
use exact_game_spatial::Grid;

struct Walkers;

impl Grid for Walkers {
    const CELL: f32 = 2.0;
    const COARSE: u32 = 64;
}

impl crate::Limits for Walkers {
    const PAIRS: usize = 8;
    const BODIES: bool = true;
}

impl Game for Walkers {
    type Args = ();
    fn registration() -> Registration {
        crate::register::<Self>(collide::register::<Self>(Registration::new()))
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
}

fn blocker_placement(_raw: bool) -> (Vec<u8>, Vec<u8>) {
    let mut sim = Sim::new::<Walkers>((), 1, Identity::default()).unwrap();
    let c = Character::new(0.5, 2.0);
    let blocker = Pose {
        translation: Vec3::new(2.0, -0.0, 0.0),
        rotation: math::Quat {
            w: 2.0,
            ..math::Quat::IDENTITY
        },
        ..Pose::IDENTITY
    };
    let (me, other) = sim.edit(|w| {
        (
            w.spawn((Transform(Pose::IDENTITY), c)),
            w.spawn((Transform(blocker), c, Body { on: c.touches })),
        )
    });
    #[cfg(debug_assertions)]
    if _raw {
        sim.inject_hier(exact_game_core::HierFault::CopyAsGiven);
    }
    let actual = sim.edit(|w| {
        let reach = bodies(w).unwrap();
        let mover = Mover::new(collide::of(w), c, me, 0, Lists::default());
        let cast = Cast {
            shape: mover.shape,
            pose: Pose::IDENTITY,
            motion: Vec3::X * 3.0,
            filter: mover.filter,
        };
        let mut lists = Lists::default();
        let mut inputs = Vec::new();
        body_hits_placing(&mover, &cast, reach, &mut lists, |shape, offset, pose| {
            inputs.push(exact_game_core::data::encode(pose));
            Placed::new(shape, offset, pose)
        });
        assert_eq!(
            lists.0.iter().map(|hit| hit.entity).collect::<Vec<_>>(),
            [other]
        );
        assert_eq!(inputs.len(), 1);
        inputs.pop().unwrap()
    });
    let upright = Pose {
        translation: blocker.admitted().translation,
        ..Pose::IDENTITY
    };
    (actual, exact_game_core::data::encode(&upright))
}

#[test]
fn the_blocker_is_placed_at_its_admitted_translation() {
    let (actual, expected) = blocker_placement(false);
    assert_eq!(actual, expected);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_raw_blocker_translation_is_refused_at_placement() {
    let (mut actual, expected) = blocker_placement(true);
    assert_eq!(&actual[4..8], &(-0.0f32).to_le_bytes());
    actual[4..8].copy_from_slice(&0.0f32.to_le_bytes());
    assert_eq!(actual, expected);
}
