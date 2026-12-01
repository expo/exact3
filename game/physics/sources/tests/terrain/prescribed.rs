//! Prescribed collision between terrain, static meshes and a squeezed body.
use super::*;

#[test]
fn two_registered_terrains_meet_on_their_prescribed_paths() {
    for (field, moving_field) in [(false, false), (true, false), (false, true), (true, true)] {
        if (field || moving_field) && !SPATIAL {
            continue;
        }
        for create_first in [true, false] {
            for meets in [true, false] {
                let mut s = sim();
                let (fixed, carrier) = s.edit(|w| {
                    let fixed = create_first.then(|| w.spawn(()));
                    let e = body(w, if meets { 0. } else { 6. }, 3., 1, circle(0.1));
                    w.remove::<Collider>(e);
                    (fixed.unwrap_or_else(|| w.spawn(())), e)
                });
                let start = s.world().require::<Transform>(carrier).0;
                let end = Pose {
                    translation: start.translation - Vec3::Y * 6.,
                    ..start
                };
                let draw = Draw::new(Law::Advance, || 0);
                let mut fixed_floor = Floor::new(&draw, fixed);
                let mut carried = Floor::new(&draw, carrier);
                s.edit(|w| move_kinematic(w, carrier, KinematicMotion::Pose(end)))
                    .unwrap();
                let before = s.hash();
                let mut b = ample();
                let binding = |collider, root| src::Binding {
                    collider,
                    root,
                    on: 1,
                    touches: 1,
                    friction: 0.,
                    restitution: 0.,
                };
                let r = s.edit(|w| {
                    sources::step(
                        w,
                        &mut [
                            carried.input(
                                moving_field,
                                binding(carrier, Some(carrier)),
                                src::SourceMotion::Advance {
                                    previous: start,
                                    current: end,
                                },
                            ),
                            fixed_floor.input(
                                field,
                                binding(fixed, None),
                                src::SourceMotion::Fixed,
                            ),
                        ],
                        &mut b,
                    )
                });
                if meets {
                    assert!(
                        matches!(r, Err(src::Refusal::Physics(StepError::IncompatiblePrescribedPaths(p))) if [p.low.to_entity(), p.high.to_entity()].contains(&carrier) && [p.low.to_entity(), p.high.to_entity()].contains(&fixed)),
                        "{r:?} field={field} moving_field={moving_field}"
                    );
                    assert_eq!(s.hash(), before);
                    assert_eq!(b.used(Charge::Visits), 0);
                } else {
                    r.unwrap();
                }
            }
        }
    }
}
#[test]
fn a_carried_tile_meets_an_ordinary_static_mesh() {
    if !SPATIAL {
        return;
    }
    let mut s = sim();
    let owner = s.edit(|w| {
        plain_field(
            w,
            vec![
                Vec3::new(-4., 0., -3.),
                Vec3::new(0., 0., 5.),
                Vec3::new(5., 0., -3.),
            ],
            vec![[0, 1, 2]],
        );
        let root = body(w, 0., 4., 1, circle(0.1));
        w.remove::<Collider>(root);
        root
    });
    let mut floor = Floor::new(&Draw::new(Law::Advance, || 0), owner);
    let start = s.world().require::<Transform>(owner).0;
    let end = Pose {
        translation: -start.translation,
        ..start
    };
    s.edit(|w| move_kinematic(w, owner, KinematicMotion::Pose(end)))
        .unwrap();
    let mut b = ample();
    let before = s.hash();
    let r = s.edit(|w| {
        floor.step(
            w,
            false,
            src::SourceMotion::Advance {
                previous: start,
                current: end,
            },
            &mut b,
        )
    });
    assert!(
        matches!(
            r,
            Err(src::Refusal::Physics(
                StepError::IncompatiblePrescribedPaths(_)
            ))
        ),
        "{r:?}"
    );
    assert_eq!(s.hash(), before);
}

#[test]
fn a_dynamic_squeeze_names_its_two_terrain_roots() {
    let mut s = sim();
    let (fixed, body_id, carrier) = s.edit(|w| {
        let fixed = w.spawn(());
        let mobile = body(w, 0.6, 0.5, 2, circle(0.2));
        select_sweep(w, mobile, true);
        let root = body(w, -2., 0., 1, circle(0.1));
        w.remove::<Collider>(root);
        (fixed, mobile, root)
    });
    let mut draw = Draw::new(Law::Advance, || 0);
    draw.tiles = vec![(0, SOLID)];
    let mut left = Floor::new(&draw, carrier);
    draw.tiles = vec![(1, SOLID)];
    let mut right = Floor::new(&draw, fixed);
    let start = s.world().require::<Transform>(carrier).0;
    let end = Pose::IDENTITY;
    s.edit(|w| move_kinematic(w, carrier, KinematicMotion::Pose(end)))
        .unwrap();
    let binding = |collider, root| src::Binding {
        collider,
        root,
        on: 1,
        touches: !0,
        friction: 0.,
        restitution: 0.,
    };
    let mut b = ample();
    let before = s.hash();
    let r = s.edit(|w| {
        sources::step(
            w,
            &mut [
                left.input(
                    false,
                    binding(carrier, Some(carrier)),
                    src::SourceMotion::Advance {
                        previous: start,
                        current: end,
                    },
                ),
                right.input(false, binding(fixed, None), src::SourceMotion::Fixed),
            ],
            &mut b,
        )
    });
    let Err(src::Refusal::Physics(StepError::PrescribedSqueeze { contact, sources })) = r else {
        panic!("expected squeeze, got {r:?}")
    };
    assert!([contact.low.to_entity(), contact.high.to_entity()].contains(&body_id));
    let roots = sources.map(|s| s.to_entity());
    assert!(roots.contains(&fixed) && roots.contains(&carrier));
    assert_eq!(s.hash(), before);
    assert_eq!(b.used(Charge::Retained), 0);
}
