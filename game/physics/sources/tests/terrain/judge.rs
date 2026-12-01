//! Generated rigid scenes checked from the body's support height, its
//! velocity, the plain geometry and the saved boundary of a refused tick.
use super::*;
use exact_game_physics_sources::{
    self as src,
    tiles::{Cell, Layer, ONE_WAY, SOLID},
};
use src::rigid::Charge;
use std::collections::BTreeMap;

include!("scene.rs");
#[path = "depth.rs"]
mod depth;
fn moving(l: Law) -> bool {
    matches!(l, Law::Advance | Law::Jump)
}
fn run(d: &Draw, absent: bool, field: bool) -> Result<(), String> {
    let (mut s, mut plain) = (sim(), sim());
    let fixed = src::SourceMotion::Fixed;
    let (shape, half) = d.shape();
    let base = if field { 0. } else { 1. };
    let x = d.offset as f32
        + match d.law {
            Law::Seam => 1.5,
            Law::HeightEdit => 1.,
            _ => 0.5,
        };
    let y = match d.law {
        Law::Crossing => base + 2.,
        Law::Fold => (d.height(0, 1) + d.height(1, 1)) * 0.5 + half + 0.12,
        Law::FromBelow => base - 1.6,
        Law::Depth | Law::Plain => base + 1.,
        Law::Advance | Law::Jump => base + 1.5,
        _ => base + half,
    };
    let vx = if d.law == Law::Seam { d.speed } else { 0. };
    let vy = if d.law == Law::Fold {
        -20.
    } else if d.law == Law::Crossing {
        -300.
    } else if d.law == Law::FromBelow {
        180.
    } else {
        0.
    };
    let owner = s.edit(|w| {
        let e = body(w, 0., 0., u8::from(moving(d.law)), circle(0.1));
        w.remove::<Collider>(e);
        e
    });
    let mut floor = Floor::new(d, owner);
    let add = |w: &mut World| {
        let e = body(w, x, y, 2, shape);
        w.insert(
            e,
            Material {
                friction: 0.,
                restitution: 0.,
            },
        );
        velocity(w, e, vx, vy);
        select_sweep(w, e, true);
        e
    };
    let a = s.edit(add);
    let p = plain.edit(|w| {
        if field {
            let (vs, ts) = d.mesh();
            plain_field(w, vs, ts);
        } else {
            for &(i, _) in &d.tiles {
                let b = body(w, (d.offset + i) as f32 + 0.5, 0.5, 0, block(0.5, 0.5));
                w.insert(
                    b,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
            }
        }
        add(w)
    });
    let tick = |s: &mut Sim, f: &mut Floor, mo| -> Result<(), String> {
        s.edit(|w| {
            if absent {
                step(w).map_err(src::Refusal::from)
            } else {
                f.step(w, field, mo, &mut ample())
            }
        })
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
    };
    if matches!(d.law, Law::Refused | Law::Section) {
        let before = s.save();
        let mut b = if d.law == Law::Refused {
            src::Budget::new(0, 1 << 28)
        } else {
            ample()
        };
        let result = s.edit(|w| {
            if absent {
                step(w).map_err(src::Refusal::from)
            } else {
                floor.step(w, field, fixed, &mut b)
            }
        });
        let ok = match d.law {
            Law::Refused => matches!(
                result,
                Err(src::Refusal::Source(src::SourceError::Capacity { .. }))
            ),
            _ => matches!(
                result,
                Err(src::Refusal::Source(src::SourceError::PlanarSection { .. }))
            ),
        };
        return (ok
            && s.save() == before
            && b.used(Charge::Retained) == 0
            && b.used(Charge::Visits) == 0)
            .then_some(())
            .ok_or_else(|| format!("{result:?}"));
    }
    let pos = |s: &Sim, e| s.world().get::<Transform>(e).unwrap().0.translation;
    if moving(d.law) {
        let old = Pose::IDENTITY;
        let at = Pose {
            translation: Vec3::new(0., 4., 0.),
            ..old
        };
        s.edit(|w| {
            let mut v = *w.require::<Speed>(a);
            v.flags = FLAG_ASLEEP;
            v.quiet_ticks = 120;
            set(w, a, v);
            if d.law == Law::Advance {
                move_kinematic(w, owner, KinematicMotion::Pose(at)).unwrap();
            } else {
                w.insert(owner, Transform(at));
            }
        });
        let m = if d.law == Law::Advance {
            src::SourceMotion::Advance {
                previous: old,
                current: at,
            }
        } else {
            src::SourceMotion::Jump {
                previous: Some(old),
                current: at,
            }
        };
        tick(&mut s, &mut floor, m)?;
        let end = pos(&s, a).y;
        if d.law == Law::Jump {
            let landing = s.edit(|w| {
                let e = body(w, d.offset as f32 + 0.5, base + 6., 2, circle(0.2));
                velocity(w, e, 0., -220.);
                select_sweep(w, e, true);
                e
            });
            tick(
                &mut s,
                &mut floor,
                src::SourceMotion::Advance {
                    previous: at,
                    current: at,
                },
            )?;
            if pos(&s, landing).y < base + 4. + 0.2 - DEPTH {
                return Err(format!("jump destination y={}", pos(&s, landing).y));
            }
        }
        return (if d.law == Law::Advance {
            end >= base + 4. + half - DEPTH
        } else {
            (end - y).abs() < DEPTH
        })
        .then_some(())
        .ok_or_else(|| format!("y={end}"));
    }
    let steps = match d.law {
        Law::Crossing | Law::Fold | Law::FromBelow => 1,
        Law::Seam => (0.95 / (d.speed.abs() / 60.)).ceil() as usize,
        _ => 160,
    };
    for n in 0..steps {
        tick(&mut s, &mut floor, fixed)?;
        let q = pos(&s, a);
        let bottom = q.y - half;
        if matches!(d.law, Law::Depth | Law::Crossing | Law::Seam) && bottom < base - DEPTH {
            return Err(format!("tick {n} bottom={bottom}"));
        }
        if d.law == Law::Plain {
            plain.edit(step).map_err(|e| format!("control {e:?}"))?;
        }
    }
    let q = pos(&s, a);
    let v = *s.world().get::<Speed>(a).unwrap();
    match d.law {
        Law::Fold => {
            let pose = s.world().get::<Transform>(a).unwrap().0;
            let (vs, ts) = d.mesh();
            let deepest = depth::terrain(
                shape,
                pose,
                ts.into_iter().map(|tri| tri.map(|i| vs[i as usize])),
            );
            if deepest > DEPTH {
                Err(format!("fold depth={deepest} p={q:?}"))
            } else {
                Ok(())
            }
        }
        Law::FromBelow if q.y < base + half => Err(format!("caught below y={}", q.y)),
        Law::Plain if (q.y - pos(&plain, p).y).abs() > 0.025 => {
            Err(format!("source={} plain={}", q.y, pos(&plain, p).y))
        }
        Law::Seam
            if (v.linear[0] - vx).abs() > 0.02
                || (q.x - x - vx * steps as f32 / 60.).abs() > 0.025
                || v.linear.get(2).is_some_and(|z| z.abs() > 0.02) =>
        {
            Err(format!("x={} v={:?}", q.x, v.linear))
        }
        Law::Removed | Law::Untouched | Law::HeightEdit => {
            if v.flags & FLAG_ASLEEP == 0 || (q.y - base - half).abs() > 0.025 {
                return Err(format!("did not sleep on support: y={}", q.y));
            }
            if field {
                assert!(floor.heights.set(d.first_sample.map(|n| n + 1), -1.));
            } else {
                let cell = if d.law == Law::Untouched {
                    [d.offset + 5, 0]
                } else {
                    [d.offset, 0]
                };
                let flag = if d.law == Law::Untouched && floor.layer.get(cell).flags == 0 {
                    SOLID
                } else {
                    0
                };
                floor.layer.set(
                    cell,
                    Cell {
                        tile: 1,
                        flags: flag,
                    },
                );
                floor
                    .watch
                    .observe(owner, &floor.layer, &mut floor.edits)
                    .unwrap();
            }
            for _ in 0..3 {
                tick(&mut s, &mut floor, fixed)?;
            }
            let after = *s.world().get::<Speed>(a).unwrap();
            let fell = after.flags & FLAG_ASLEEP == 0 && pos(&s, a).y < q.y - 0.001;
            let slept = after.flags & FLAG_ASLEEP != 0 && pos(&s, a) == q;
            if if d.law == Law::Untouched { slept } else { fell } {
                Ok(())
            } else {
                Err(format!(
                    "after edit y={} flags={}",
                    pos(&s, a).y,
                    after.flags
                ))
            }
        }
        _ => Ok(()),
    }
}
fn evaluate(
    seed: u32,
    absent: bool,
    counts: &mut BTreeMap<Law, (usize, usize)>,
) -> BTreeMap<(Law, bool), String> {
    let mut n = seed;
    let mut next = || {
        n = n.wrapping_mul(1664525).wrapping_add(1013904223);
        n
    };
    let mut errors = BTreeMap::new();
    for law in [
        Law::Depth,
        Law::Crossing,
        Law::Seam,
        Law::Removed,
        Law::Untouched,
        Law::Refused,
        Law::Plain,
        Law::Advance,
        Law::Jump,
        Law::HeightEdit,
        Law::Section,
        Law::FromBelow,
        Law::Fold,
    ] {
        for field in [false, true] {
            if law == Law::FromBelow && field
                || law == Law::Fold && !field
                || field && !SPATIAL && law != Law::Section
                || law == Law::Section && (!field || SPATIAL)
                || law == Law::HeightEdit && !field
                || field && matches!(law, Law::Removed | Law::Untouched)
            {
                continue;
            }
            counts.entry(law).or_default().0 += 1;
            let mut d = Draw::new(law, &mut next);
            d.offset = next() as i32 % 5;
            if seed == 212 || seed == 42 {
                d.offset = -12 - d.offset.abs();
                d.first_sample = [d.offset, -1];
            }
            if law == Law::Seam && seed != 103 {
                d.speed = -d.speed;
            }
            if let Err(mut why) = run(&d, absent, field) {
                counts.entry(law).or_default().1 += 1;
                if absent {
                    errors.insert((law, field), why);
                    continue;
                }
                let mut try_smaller = |less: Draw| {
                    if let Err(failure) = run(&less, absent, field) {
                        why = failure;
                        return Some(less);
                    }
                    None
                };
                if field {
                    let min = match law {
                        Law::Seam => 4,
                        Law::Fold | Law::HeightEdit => 3,
                        _ => 2,
                    };
                    let mut i = d.levels.len();
                    while i > 0 && d.levels.len() > min {
                        i -= 1;
                        let mut less = d.clone();
                        less.levels.remove(i);
                        if let Some(smaller) = try_smaller(less) {
                            d = smaller;
                        }
                    }
                } else {
                    for i in (0..d.tiles.len()).rev() {
                        let x = d.tiles[i].0;
                        if law == Law::Seam && (x == 1 || x == 2) || law != Law::Seam && x == 0 {
                            continue;
                        }
                        let mut less = d.clone();
                        less.tiles.remove(i);
                        if let Some(smaller) = try_smaller(less) {
                            d = smaller;
                        }
                    }
                }
                if d.offset != 0 {
                    let mut less = d.clone();
                    less.offset = 0;
                    if let Some(smaller) = try_smaller(less) {
                        d = smaller;
                    }
                }
                for shape in [1, 0, 2] {
                    if shape == d.shape {
                        break;
                    }
                    let mut less = d.clone();
                    less.shape = shape;
                    if let Some(smaller) = try_smaller(less) {
                        d = smaller;
                        break;
                    }
                }
                let scene = if field {
                    format!("height lines {:?} middle ridge {}", d.levels, d.ridge)
                } else {
                    format!("tiles {:?}", d.tiles)
                };
                errors.insert(
                    (law, field),
                    format!(
                        "seed={seed} {law:?} {scene} at x={} {:?} {why}",
                        d.offset,
                        d.shape().0
                    ),
                );
            }
        }
    }
    errors
}
#[test]
fn source_ground_laws() {
    let mut total = 0;
    let mut counts = BTreeMap::new();
    for seed in [17, 103, 811, 212, 42] {
        let errors = evaluate(seed, false, &mut counts);
        for e in errors.values() {
            eprintln!("{e}");
        }
        eprintln!("seed {seed}: {} failures", errors.len());
        total += errors.len();
    }
    for (law, (cases, failures)) in counts {
        eprintln!("law={law:?} cases={cases} failures={failures}");
    }
    assert_eq!(total, 0);
}
#[test]
fn seeded_missing_ground() {
    let mut counts = BTreeMap::new();
    for seed in [17, 103, 811, 212, 42] {
        let errors = evaluate(seed, true, &mut counts);
        eprintln!("omitted source seed {seed}: {} failures", errors.len());
        for law in [
            Law::Depth,
            Law::Crossing,
            Law::Seam,
            Law::Removed,
            Law::Untouched,
            Law::Plain,
            Law::Refused,
            Law::Advance,
        ] {
            assert!(errors.contains_key(&(law, false)), "{law:?}");
        }
    }
    for (law, (cases, rejected)) in counts {
        eprintln!("omitted={law:?} cases={cases} rejected={rejected}");
        assert_eq!(rejected, if law == Law::FromBelow { 0 } else { cases });
    }
}

#[test]
fn refusal_after_an_earlier_source_keeps_both_records_and_the_shared_budget() {
    let mut s = sim();
    let d = Draw::new(Law::Refused, || 1);
    let mut floors = s.edit(|w| {
        [0, 1].map(|_| {
            let e = body(w, 0., 0., 0, circle(0.1));
            w.remove::<Collider>(e);
            Floor::new(&d, e)
        })
    });
    let before = s.save();
    let mut budget = src::Budget::new(64, 10000);
    let mut inputs = floors.each_mut().map(|f| src::Input::Tiles {
        binding: src::Binding {
            collider: f.owner,
            root: None,
            on: 1,
            touches: 1,
            friction: 0.,
            restitution: 0.,
        },
        motion: src::SourceMotion::Fixed,
        layer: &f.layer,
        edits: &mut f.edits,
        watch: &f.watch,
    });
    let outcome = s.edit(|w| sources::step(w, &mut inputs, &mut budget));
    assert!(matches!(
        outcome,
        Err(src::Refusal::Source(src::SourceError::Capacity {
            available: 0,
            ..
        }))
    ));
    assert_eq!(before, s.save());
    assert_eq!(budget, src::Budget::new(64, 10000));
    if let src::Input::Tiles { motion, .. } = &mut inputs[1] {
        *motion = src::SourceMotion::Advance {
            previous: Pose::IDENTITY,
            current: Pose::IDENTITY,
        };
    }
    let outcome = s.edit(|w| sources::step(w, &mut inputs, &mut src::Budget::new(0, 0)));
    assert!(matches!(outcome, Err(src::Refusal::Binding { .. })));
    assert_eq!(before, s.save());
}

#[test]
fn a_jump_into_a_closed_tile_refuses_before_settlement() {
    let mut s = sim();
    let owner = s.edit(|w| {
        let e = body(w, 0., 0., 1, circle(0.1));
        w.remove::<Collider>(e);
        e
    });
    let b = s.edit(|w| body(w, 0.5, 4.5, 2, circle(0.2)));
    let mut floor = Floor::new(&Draw::new(Law::Jump, || 1), owner);
    let at = Pose {
        translation: Vec3::Y * 4.,
        ..Pose::IDENTITY
    };
    s.edit(|w| w.insert(owner, Transform(at)));
    let mo = src::SourceMotion::Jump {
        previous: Some(Pose::IDENTITY),
        current: at,
    };
    let before = s.save();
    let mut budget = ample();
    let result = s.edit(|w| floor.step(w, false, mo, &mut budget));
    assert_eq!(
        result.err(),
        Some(src::Refusal::Embedded { owner, body: b })
    );
    assert_eq!(budget.used(Charge::Visits), 0);
    assert_eq!(s.save(), before);
    s.edit(|w| {
        w.insert(
            b,
            Transform(Pose {
                translation: Vec3::Y * 8.,
                ..Pose::IDENTITY
            }),
        )
    });
    s.edit(|w| floor.step(w, false, mo, &mut budget)).unwrap();
}

#[test]
fn a_jump_renews_a_pair_at_its_destination_without_reusing_support() {
    use exact_game_collide::Phase;
    let mut s = sim();
    let owner = s.edit(|w| {
        let e = body(w, 0., 0., 1, circle(0.1));
        w.remove::<Collider>(e);
        e
    });
    let b = s.edit(|w| body(w, 0.5, 1.2, 2, circle(0.2)));
    let mut floor = Floor::new(&Draw::new(Law::Jump, || 1), owner);
    let at = Pose::IDENTITY;
    for _ in 0..80 {
        s.edit(|w| {
            floor.step(
                w,
                false,
                src::SourceMotion::Advance {
                    previous: at,
                    current: at,
                },
                &mut ample(),
            )
        })
        .unwrap();
    }
    let to = Pose {
        translation: Vec3::new(-1., 0., 0.),
        ..at
    };
    s.edit(|w| w.insert(owner, Transform(to)));
    s.edit(|w| {
        floor.step(
            w,
            false,
            src::SourceMotion::Jump {
                previous: Some(at),
                current: to,
            },
            &mut ample(),
        )
    })
    .unwrap();
    let phases: Vec<_> = s
        .world()
        .resource::<PublishedContacts>()
        .0
        .iter()
        .filter(|e| e.low == owner && e.high == b)
        .map(|e| e.phase)
        .collect();
    assert_eq!(phases, [Phase::Ended, Phase::Began]);
}

#[test]
fn one_patch_can_support_a_bridge_over_a_hole_and_leave_the_hole_open() {
    let mut s = sim();
    let owner = s.edit(|w| w.spawn(()));
    let mut draw = Draw::new(Law::Seam, || 0);
    draw.tiles = vec![(0, SOLID), (2, SOLID)];
    let mut f = Floor::new(&draw, owner);
    let bar = s.edit(|w| body(w, 1.5, 1.2, 2, block(1.25, 0.2)));
    for _ in 0..130 {
        s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut ample()))
            .unwrap();
    }
    assert!(s.world().require::<Speed>(bar).flags & FLAG_ASLEEP != 0);
    let y = s.world().require::<Transform>(bar).0.translation.y;
    assert!((y - 1.2).abs() < DEPTH);
    s.edit(|w| w.despawn(bar));
    let ball = s.edit(|w| body(w, 1.5, 1.5, 2, circle(0.15)));
    s.edit(|w| velocity(w, ball, 0., -180.));
    s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut ample()))
        .unwrap();
    assert!(s.world().require::<Transform>(ball).0.translation.y < 0.);
}

#[test]
fn an_exposed_feature_is_shared_at_a_corner_and_distinct_after_8192_cells() {
    use src::rigid::{Part, PartFeature};
    let slots = src::Slots::default();
    let mut names = src::Names::default();
    let owner = Entity {
        index: 1,
        generation: 0,
    };
    let mut name = |x: i32| {
        let mut f = PartFeature {
            ordinal: 0,
            exposed: true,
        };
        names
            .feature(&slots, owner, Part::cell([x, 0]), &mut f)
            .unwrap();
        f.ordinal
    };
    let a = name(0);
    assert_eq!(a, name(-1));
    let b = name(8191);
    assert_eq!(b, name(8192));
    assert_ne!(a, b);
}

#[test]
fn the_game_can_lend_a_source_and_settle_its_shared_record_after_acceptance() {
    let mut s = sim();
    let owner = s.edit(|w| w.spawn(()));
    let mut f = Floor::new(&Draw::new(Law::Removed, || 0), owner);
    f.layer.set([0, 0], Cell::default());
    f.watch.observe(owner, &f.layer, &mut f.edits).unwrap();
    let source = src::rigid::RigidTiles {
        binding: src::Binding {
            collider: owner,
            root: None,
            on: 1,
            touches: !0,
            friction: 0.,
            restitution: 0.,
        },
        motion: src::SourceMotion::Fixed,
        layer: &f.layer,
        edits: &f.edits,
        watch: &f.watch,
    };
    s.edit(|w| sources::step(w, &mut [src::Input::TileSource(&source)], &mut ample()))
        .unwrap();
    assert_eq!(f.edits.pending(), 1);
    let saved = s.world().resource::<SavedGround>();
    let receipt = tile_receipt(&saved, owner);
    f.edits.settle(receipt);
    assert_eq!(f.edits.pending(), 0);
}

#[test]
fn the_middle_of_a_turn_can_strike_a_sleeping_body_outside_both_endpoints() {
    let mut s = sim();
    let (owner, e) = s.edit(|w| {
        no_gravity(w);
        let root = body(w, 0., 0., 1, circle(0.1));
        w.remove::<Collider>(root);
        let e = body(w, 2.4, 2.6, 2, circle(0.15));
        let mut v = *w.require::<Speed>(e);
        v.flags = FLAG_ASLEEP;
        v.quiet_ticks = 120;
        set(w, e, v);
        (root, e)
    });
    let mut d = Draw::new(Law::Advance, || 0);
    d.tiles = vec![(3, SOLID)];
    let mut f = Floor::new(&d, owner);
    let at = Pose {
        rotation: exact_game_math::Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2),
        ..Pose::IDENTITY
    };
    s.edit(|w| move_kinematic(w, owner, KinematicMotion::Pose(at)))
        .unwrap();
    s.edit(|w| {
        f.step(
            w,
            false,
            src::SourceMotion::Advance {
                previous: Pose::IDENTITY,
                current: at,
            },
            &mut ample(),
        )
    })
    .unwrap();
    let p = s.world().require::<Transform>(e).0.translation;
    assert!(
        (p - Vec3::new(2.4, 2.6, 0.)).length() > 0.05,
        "turn left the body at {p:?}"
    );
    assert_eq!(s.world().require::<Speed>(e).flags & FLAG_ASLEEP, 0);
}

#[test]
fn a_refusal_during_listing_or_the_rigid_solve_can_retry_the_same_pending_write() {
    let mut s = sim();
    let owner = s.edit(|w| w.spawn(()));
    let mut f = Floor::new(&Draw::new(Law::Removed, || 0), owner);
    s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut ample()))
        .unwrap();
    s.edit(|w| body(w, 0.5, 1.19, 2, circle(0.2)));
    f.layer.set([1, 0], Cell::EMPTY);
    f.watch.observe(owner, &f.layer, &mut f.edits).unwrap();
    let before = s.save();
    let mut b = src::Budget::new(9, 1 << 20);
    assert!(matches!(
        s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut b)),
        Err(src::Refusal::Source(src::SourceError::Capacity {
            charge: Charge::Visits,
            available: 0,
            ..
        }))
    ));
    assert_eq!(s.save(), before);
    assert_eq!(f.edits.pending(), 1);
    assert_eq!(b.used(Charge::Retained), 0);
    s.edit(|w| w.resource_mut::<Limits>().max_manifolds = 0);
    let before = s.save();
    let mut b = ample();
    assert!(matches!(
        s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut b)),
        Err(src::Refusal::Physics(StepError::Capacity {
            field: "max_manifolds",
            ..
        }))
    ));
    assert_eq!(s.save(), before);
    assert_eq!(f.edits.pending(), 1);
    assert_eq!(b.used(Charge::Visits), 0);
    s.edit(|w| w.resource_mut::<Limits>().max_manifolds = 64);
    s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut b))
        .unwrap();
    assert_eq!(f.edits.pending(), 0);
}

#[test]
fn an_impact_can_send_a_second_body_into_a_source_outside_its_first_leaf() {
    fn scene(present: bool) -> f32 {
        let mut s = sim();
        let (owner, target) = s.edit(|w| {
            no_gravity(w);
            let owner = w.spawn(());
            let a = body(w, -3., 0.5, 2, circle(0.2));
            velocity(w, a, 260., 0.);
            let b = body(w, -1., 0.5, 2, circle(0.2));
            for e in [a, b] {
                select_sweep(w, e, true);
                w.insert(
                    e,
                    Material {
                        friction: 0.,
                        restitution: 1.,
                    },
                );
            }
            (owner, b)
        });
        let mut d = Draw::new(Law::Crossing, || 1);
        d.tiles = vec![(0, SOLID)];
        let mut f = Floor::new(&d, owner);
        s.edit(|w| {
            if present {
                let before = w.resource::<Metas>().0.len();
                let mut short = src::Budget::new(89, 1 << 20);
                assert!(matches!(
                    f.step(w, false, src::SourceMotion::Fixed, &mut short),
                    Err(src::Refusal::Source(src::SourceError::Capacity {
                        charge: Charge::Visits,
                        ..
                    }))
                ));
                assert_eq!(short.used(Charge::Visits), 0);
                assert_eq!(before, w.resource::<Metas>().0.len());
                let mut b = src::Budget::new(90, 1 << 20);
                let result = f.step(w, false, src::SourceMotion::Fixed, &mut b);
                assert_eq!(b.used(Charge::Visits), 90);
                result
            } else {
                step(w).map_err(src::Refusal::from)
            }
        })
        .unwrap();
        if present {
            let hits = s.world().resource::<Impacts>();
            assert!(hits.iter().any(|i| i.low.to_entity() == owner
                && i.high.to_entity() == target
                && i.impulse > 0.));
        }
        let x = s.world().require::<Transform>(target).0.translation.x;
        x
    }
    assert!(scene(false) > 0.5);
    let at = scene(true);
    assert!(at <= -0.2 + DEPTH, "redirected body x={at}");
}

#[test]
fn an_advancing_source_meets_a_stationary_prescribed_body_on_its_path() {
    let mut s = sim();
    let owner = s.edit(|w| {
        let e = body(w, 0., 0., 1, circle(0.1));
        w.remove::<Collider>(e);
        body(w, 0.5, 2.5, 0, circle(0.2));
        e
    });
    let mut f = Floor::new(&Draw::new(Law::Advance, || 0), owner);
    let at = Pose {
        translation: Vec3::Y * 4.,
        ..Pose::IDENTITY
    };
    s.edit(|w| move_kinematic(w, owner, KinematicMotion::Pose(at)))
        .unwrap();
    let before = s.save();
    let mut b = ample();
    let result = s.edit(|w| {
        f.step(
            w,
            false,
            src::SourceMotion::Advance {
                previous: Pose::IDENTITY,
                current: at,
            },
            &mut b,
        )
    });
    assert!(
        matches!(
            result,
            Err(src::Refusal::Physics(
                StepError::IncompatiblePrescribedPaths { .. }
            ))
        ),
        "{result:?}"
    );
    assert_eq!(s.save(), before);
    assert_eq!(b.used(Charge::Visits), 0);
}

#[test]
fn seeded_closed_platform_stops_the_draw_from_below() {
    let mut scene = Draw::new(Law::FromBelow, || 1);
    assert!(run(&scene, false, false).is_ok());
    scene.tiles[0].1 = SOLID;
    assert!(run(&scene, false, false).is_err());
}
#[test]
fn implicit_source_rows_and_selected_geometry_obey_the_rigid_limits() {
    let mut s = sim();
    let owner = s.edit(|w| w.spawn(()));
    let mut f = Floor::new(&Draw::new(Law::Depth, || 0), owner);
    s.edit(|w| w.resource_mut::<Limits>().max_colliders = 0);
    let mut b = ample();
    let before = s.hash();
    let r = s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut b));
    assert!(matches!(
        r,
        Err(src::Refusal::Physics(StepError::Capacity {
            field: "max_colliders",
            required: 1,
            ..
        }))
    ));
    assert_eq!(s.hash(), before);
    s.edit(|w| {
        w.insert_resource(limits());
        body(w, 0.5, 1.2, 2, circle(0.2));
        w.resource_mut::<Limits>().max_scratch_bytes = 700;
    });
    let before = s.hash();
    let r = s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut b));
    assert!(matches!(
        r,
        Err(src::Refusal::Physics(StepError::Capacity {
            field: "max_scratch_bytes",
            ..
        }))
    ));
    assert_eq!(s.hash(), before);
    assert_eq!(b.used(Charge::Retained), 0);
}

#[test]
fn the_child_owns_the_contact_and_its_kinematic_root_owns_the_travel() {
    let mut s = sim();
    let start = Pose {
        translation: Vec3::Z * if SPATIAL { 0. } else { 4096. },
        ..Pose::IDENTITY
    };
    let (root, owner, b) = s.edit(|w| {
        let root = body(w, 0., 0., 1, circle(0.1));
        w.remove::<Collider>(root);
        w.insert(root, Transform(start));
        let owner = w.spawn((Transform(Pose::IDENTITY),));
        w.set_parent(owner, Some(root)).unwrap();
        let b = body(w, 0.5, 2.5, 2, circle(0.2));
        (root, owner, b)
    });
    let mut f = Floor::new(&Draw::new(Law::Advance, || 0), owner);
    let at = Pose {
        translation: start.translation + Vec3::Y * 4.,
        ..start
    };
    s.edit(|w| move_kinematic(w, root, KinematicMotion::Pose(at)))
        .unwrap();
    let binding = src::Binding {
        collider: owner,
        root: Some(root),
        on: 1,
        touches: !0,
        friction: 0.,
        restitution: 0.,
    };
    let m = src::SourceMotion::Advance {
        previous: start,
        current: at,
    };
    s.edit(|w| f.bound_step(w, false, binding, m, &mut ample()))
        .unwrap();
    let pos = s.world().require::<Transform>(b).0.translation;
    assert!(
        pos.y >= 5.2 - DEPTH,
        "carried tile left its body at {pos:?}"
    );
    assert!(s
        .world()
        .resource::<Impacts>()
        .iter()
        .any(|i| i.low.to_entity() == owner && i.high.to_entity() == b));
    s.edit(|w| {
        w.insert(
            owner,
            Transform(Pose {
                translation: Vec3::X,
                ..Pose::IDENTITY
            }),
        )
    });
    let before = s.hash();
    let result = s.edit(|w| {
        f.bound_step(
            w,
            false,
            binding,
            src::SourceMotion::Advance {
                previous: at,
                current: at,
            },
            &mut ample(),
        )
    });
    assert!(matches!(result,Err(src::Refusal::Binding{owner:e,..}) if e==owner));
    assert_eq!(s.hash(), before);
}

#[path = "prescribed.rs"]
mod prescribed;
#[path = "refusal.rs"]
mod refusal;

#[path = "rest.rs"]
mod rest;
