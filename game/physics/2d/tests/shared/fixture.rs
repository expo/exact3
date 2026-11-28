//! The fixture the shared tables edit, each edit the tier admits, and what
//! the tables compare.
use super::{common::*, edit_tier::*};

/// Ticks each table compares from a capture.
pub(super) const TICKS: u64 = 120;

#[derive(Clone, Copy)]
pub(super) struct Fixture {
    pub support: Entity,
    pub passenger: Entity,
    pub joint: Entity,
    pub anchor: Entity,
    pub bob: Entity,
    pub hull: Entity,
    /// A sleeper joined to nothing.
    pub drifter: Entity,
    /// An authored two-part body resting on the support.
    pub assembly: Entity,
}

impl Fixture {
    pub(super) fn new(w: &mut World, kinematic: bool) -> Self {
        no_gravity(w);
        let support = body(
            w,
            0.,
            -0.5,
            if kinematic {
                MotionKind::KINEMATIC
            } else {
                MotionKind::STATIC
            },
            block(2., 0.5),
        );
        let passenger = body(w, 0., 0.5, MotionKind::DYNAMIC, circle(0.5));
        table(w, 0.25);
        let hull = body(w, 8., 5., MotionKind::STATIC, circle(0.25));
        w.insert(
            hull,
            ShapeRef {
                table_kind: 1,
                ordinal: 0,
            },
        );
        let drifter = body(w, 9.1, 5., MotionKind::DYNAMIC, circle(0.25));
        let assembly = {
            let at = |x: f32| Pose {
                translation: Vec3::new(x, 0., 0.),
                ..Pose::IDENTITY
            };
            let parts = [
                BodyShape {
                    pose: at(-0.2),
                    ..BodyShape::new(circle(0.2))
                },
                BodyShape {
                    pose: at(0.2),
                    ..BodyShape::new(block(0.2, 0.2))
                },
            ];
            let def = BodyDef::new(Motion::Dynamic, {
                let mut pose = at(-1.4);
                pose.translation.y = 0.2;
                pose
            });
            spawn_body(w, def, &parts).expect("the fixture's assembly")
        };
        if CHILDREN {
            // The support composes a child collider, as a compound root does.
            let at = Pose {
                translation: Vec3::new(1.5, 0., 0.),
                ..Pose::IDENTITY
            };
            let child = w.spawn((Transform(at), Collider::new(block(0.25, 0.25))));
            w.set_parent(child, Some(support)).unwrap();
        }
        // The bob rests between two taut joints, so each carries a saved
        // impulse; the edited joint is visited second, after the lead joint
        // has read the velocity its seed warm-started.
        let lead = body(w, -8., 1., MotionKind::STATIC, circle(0.1));
        let anchor = body(w, -8., 5., MotionKind::STATIC, circle(0.1));
        let bob = body(w, -8., 3., MotionKind::DYNAMIC, circle(0.1));
        let held = w.spawn(());
        set(w, held, distance(lead, bob));
        let joint = w.spawn(());
        set(w, joint, distance(anchor, bob));
        Self {
            support,
            passenger,
            joint,
            anchor,
            bob,
            hull,
            drifter,
            assembly,
        }
    }
}

/// A body's engine rows, to show a refused call left them.
fn rows_of(w: &World, e: Entity) -> String {
    format!(
        "{:?} {:?} {:?} {:?} {:?} {:?}",
        w.get::<Transform>(e).map(|r| r.0),
        w.get::<Rigid>(e).map(|r| *r),
        w.get::<Velocity>(e).map(|r| *r),
        w.get::<Mass>(e).map(|r| *r),
        w.get::<Forces>(e).map(|r| *r),
        w.get::<KinematicTarget>(e).map(|r| *r),
    )
}

/// What a typed call on `e` returns, read from its rows before the call:
/// a missing root and a root of another motion are refused by name.
fn expected(
    w: &World,
    e: Entity,
    motion: u8,
    missing: &'static str,
    other: &'static str,
) -> Result<(), StepError> {
    match w.get::<Rigid>(e).map(|r| r.motion_kind) {
        None => Err(StepError::Invalid(missing)),
        Some(kind) if kind != motion || w.parent(e).is_some() => Err(StepError::Invalid(other)),
        Some(_) => Ok(()),
    }
}

/// The invalid rows an earlier edit planted that a call on `e` may read, by
/// the name the step's reader refuses them with: the step's `dt`, and on
/// `e` its mass, its coefficients, a parent, a scaled pose of it or of a
/// child, and a target row on a body that is not kinematic.
fn planted(w: &World, e: Entity) -> Vec<&'static str> {
    let mut rows = Vec::new();
    let dt = w.resource::<PhysicsConfig>().dt;
    if !(dt > 0. && dt.is_finite()) {
        rows.push("dt");
    }
    if let Some(mass) = w.get::<Mass>(e) {
        // The mass readers name it as mass, a load's reader as a coefficient.
        if !(mass.inv_mass >= 0. && mass.inv_mass.is_finite()) {
            rows.extend(["body mass properties", "body coefficients"]);
        }
    }
    if let Some(rigid) = w.get::<Rigid>(e) {
        let coefficients = [
            rigid.linear_damping,
            rigid.angular_damping,
            rigid.gravity_scale,
        ];
        if coefficients.iter().any(|c| !c.is_finite()) || rigid.linear_damping < 0. {
            rows.push("body coefficients");
        }
        if w.get::<KinematicTarget>(e).is_some() && rigid.motion_kind != MotionKind::KINEMATIC {
            rows.push("kinematic target");
        }
    }
    if w.parent(e).is_some() {
        rows.push("parented root");
    }
    let scaled = |x: Entity| {
        w.get::<Transform>(x)
            .is_some_and(|t| t.0.scale != Vec3::ONE)
    };
    if scaled(e) || w.children(e).any(scaled) {
        rows.push("rigid pose");
    }
    rows
}

/// Makes a typed call and asserts its result: the expected one, or the
/// refusal of an invalid row an earlier edit planted that is present. On a
/// refusal the target's rows are as they were.
fn checked(
    w: &mut World,
    e: Entity,
    expect: Result<(), StepError>,
    call: impl FnOnce(&mut World) -> Result<(), StepError>,
) {
    let rows = planted(w, e);
    let before = rows_of(w, e);
    let got = call(w);
    let planted = matches!(got, Err(StepError::Invalid(why)) if rows.contains(&why));
    assert!(
        got == expect || planted,
        "the typed call's result: {got:?}, expected {expect:?}, planted {rows:?}"
    );
    if got.is_err() {
        assert_eq!(rows_of(w, e), before, "a refused call leaves its rows");
    }
}

/// Seed: a valid call that refuses with the name of a row no edit planted
/// fails the matrix.
#[test]
#[should_panic(expected = "the typed call's result")]
fn a_refusal_naming_a_row_not_planted_fails() {
    let mut sim = scene();
    sim.edit(|w| {
        let e = body(w, 0., 0., MotionKind::DYNAMIC, circle(0.5));
        checked(w, e, Ok(()), |_| Err(StepError::Invalid("dt")));
    });
}

fn load(w: &World, e: Entity) -> Result<(), StepError> {
    expected(w, e, MotionKind::DYNAMIC, "body root", "dynamic body")
}

fn prescription(w: &World, e: Entity) -> Result<(), StepError> {
    expected(
        w,
        e,
        MotionKind::KINEMATIC,
        "kinematic root",
        "kinematic root",
    )
}

fn alive_root(w: &World, e: Entity) -> Result<(), StepError> {
    match w.get::<Rigid>(e) {
        Some(_) => Ok(()),
        None => Err(StepError::Invalid("body root")),
    }
}

pub(super) fn distance(a: Entity, b: Entity) -> Joint {
    Joint {
        endpoints: [a, b].map(EntityKey::from_entity),
        rest_length: 1.75,
        hertz: 4.,
        damping_ratio: 0.7,
        ..Default::default()
    }
}

/// Edits a joint's row, where the joint has not been removed.
fn joint(w: &mut World, e: Entity, edit: impl FnOnce(&mut Joint)) {
    let Some(mut row) = w.get::<Joint>(e).map(|row| *row) else {
        return;
    };
    edit(&mut row);
    set(w, e, row);
}

/// Edits a collider's row, where its body has not been removed.
fn collider(w: &mut World, e: Entity, edit: impl FnOnce(&mut Collider)) {
    let Some(mut row) = w.get::<Collider>(e).map(|row| *row) else {
        return;
    };
    edit(&mut row);
    w.insert(e, row);
}

/// Edits an engine row of a body, where the body has not been removed.
fn row<C: exact_game_core::Stored + Copy>(w: &mut World, e: Entity, edit: impl FnOnce(&mut C)) {
    let Some(mut row) = w.get::<C>(e).map(|row| *row) else {
        return;
    };
    edit(&mut row);
    set(w, e, row);
}

/// Edits a game row of a body, where the body has not been removed.
fn game_row<C: exact_game_core::Writable + Copy>(
    w: &mut World,
    e: Entity,
    edit: impl FnOnce(&mut C),
) {
    let Some(mut row) = w.get::<C>(e).map(|row| *row) else {
        return;
    };
    edit(&mut row);
    w.insert(e, row);
}

pub(super) type Edit = (&'static str, fn(&mut World, &Fixture));

/// Each edit the tier's interface admits between steps, made to the fixture.
/// An edit of a removed body or joint writes nothing.
pub(super) fn edits() -> Vec<Edit> {
    vec![
        ("gravity", |w, _| gravity(w)),
        ("settings", |w, _| {
            let mut limits = w.resource_mut::<Limits>();
            limits.max_iterations = limits.max_iterations.max(2);
            drop(limits);
            let mut config = w.resource_mut::<PhysicsConfig>();
            config.dt = 1. / 50.;
            config.contact_hertz = 20.;
            config.contact_damping_ratio = 0.8;
            config.slop = 0.01;
            config.max_push_out_speed = 2.;
            config.restitution_threshold = 0.5;
            config.linear_sleep_speed = 0.04;
            config.angular_sleep_speed = 0.04;
            config.substeps = 2;
            config.velocity_iterations = 2;
            config.relaxation_iterations = 0;
            config.quiet_ticks = match config.quiet_ticks > 2 {
                true => config.quiet_ticks - 1,
                false => config.quiet_ticks + 1,
            };
        }),
        ("limits", |w, _| {
            let mut l = *w.resource::<Limits>();
            for field in [
                &mut l.max_bodies,
                &mut l.max_colliders,
                &mut l.max_active_pairs,
                &mut l.max_manifolds,
                &mut l.max_touching_pairs,
                &mut l.max_joints,
                &mut l.max_substeps,
                &mut l.max_iterations,
                &mut l.max_constraint_rows,
                &mut l.max_ccd_advances,
                &mut l.max_impacts,
                &mut l.max_scratch_bytes,
                &mut l.max_entity_slots,
                &mut l.max_map_row_slots,
                &mut l.rebuild_keys_per_tick,
            ] {
                *field += 1;
            }
            l.max_relaxation_iterations -= 1;
            w.insert_resource(l);
        }),
        ("joint_endpoints", |w, f| {
            let endpoints = [f.anchor, f.passenger].map(EntityKey::from_entity);
            joint(w, f.joint, |j| j.endpoints = endpoints)
        }),
        ("joint_anchors", |w, f| {
            joint(w, f.joint, |j| j.anchors[1][1] = 0.25)
        }),
        ("joint_length", |w, f| {
            joint(w, f.joint, |j| j.rest_length = 1.5)
        }),
        ("joint_frequency", |w, f| {
            joint(w, f.joint, |j| j.hertz = 8.)
        }),
        ("joint_damping", |w, f| {
            joint(w, f.joint, |j| j.damping_ratio = 0.3)
        }),
        ("shape_table", |w, _| table(w, 1.)),
        ("collider_shape", |w, f| {
            collider(w, f.support, |c| c.shape = block(2., 0.6))
        }),
        ("collider_material", |w, f| {
            game_row::<Material>(w, f.support, |m| m.friction = 0.8)
        }),
        ("collider_restitution", |w, f| {
            game_row::<Material>(w, f.support, |m| m.restitution = 0.5)
        }),
        ("collider_filter", |w, f| {
            collider(w, f.support, |c| c.touches = 0)
        }),
        ("body_mass", |w, f| {
            row::<Mass>(w, f.passenger, |mass| mass.inv_mass = 0.25)
        }),
        ("body_inertia", |w, f| row::<Mass>(w, f.passenger, inertia)),
        ("body_centre", |w, f| row::<Mass>(w, f.passenger, centre)),
        ("body_ccd", |w, f| {
            row::<Rigid>(w, f.passenger, |rigid| rigid.ccd_mode = 1)
        }),
        ("body_gravity_scale", |w, f| {
            row::<Rigid>(w, f.passenger, |rigid| rigid.gravity_scale = 0.5)
        }),
        ("body_damping", |w, f| {
            row::<Rigid>(w, f.passenger, |rigid| {
                rigid.linear_damping = 0.1;
                rigid.angular_damping = 0.2;
            })
        }),
        ("body_type", |w, f| {
            row::<Rigid>(w, f.support, |rigid| {
                rigid.motion_kind = MotionKind::KINEMATIC
            })
        }),
        ("kinematic_target", |w, f| {
            let Some(mut pose) = w.get::<Transform>(f.support).map(|t| t.0) else {
                return;
            };
            pose.translation.y += 0.125;
            w.insert(f.support, KinematicTarget { pose, active: 1 });
        }),
        ("inactive_target", |w, f| {
            if w.alive(f.support) {
                w.insert(f.support, KinematicTarget::default());
            }
        }),
        ("dynamic_inactive_target", |w, f| {
            w.insert(f.passenger, KinematicTarget::default());
        }),
        ("add_body", |w, _| {
            body(w, 1., 0.5, MotionKind::STATIC, circle(0.75));
        }),
        ("remove_body", |w, f| {
            w.despawn(f.support);
        }),
        ("add_joint", |w, f| {
            let joint = w.spawn(());
            set(
                w,
                joint,
                Joint {
                    rest_length: 1.5,
                    ..distance(f.anchor, f.bob)
                },
            );
        }),
        ("remove_joint", |w, f| {
            w.despawn(f.joint);
        }),
    ]
}

/// Whether each named body sleeps, then every body's flags and quiet counter by
/// index: what the wake decided.
/// Each named body's sleep, then every body's flags and quiet counter.
pub(super) type WakeSet = (Vec<(&'static str, Option<bool>)>, Vec<(u32, u16, u16)>);

pub(super) fn wake_set(sim: &Sim, f: &Fixture) -> WakeSet {
    let world = sim.world();
    let named = [
        ("support", f.support),
        ("passenger", f.passenger),
        ("bob", f.bob),
    ];
    let asleep = |e| world.get::<Velocity>(e).map(|v| v.flags & FLAG_ASLEEP != 0);
    let named = named.map(|(name, e)| (name, asleep(e))).to_vec();
    let mut all = Vec::new();
    world
        .query::<&Velocity>()
        .for_each_entity(|e, v| all.push((e.index, v.flags, v.quiet_ticks)));
    (named, all)
}

/// The save with the tier's owed record left out: a save from a build without
/// it. The record is the save's last capability entry, asserted present.
pub(super) fn without_owed(save: &[u8], owed: &Owed) -> Vec<u8> {
    let mut with = exact_game_core::data::Writer::new();
    with.len(1);
    with.str(CAPABILITY);
    with.bytes(&exact_game_core::data::encode(owed));
    let with = with.into_bytes();
    let mut none = exact_game_core::data::Writer::new();
    none.len(0);
    assert!(save.ends_with(&with), "the save ends with its owed record");
    [&save[..save.len() - with.len()], &none.into_bytes()[..]].concat()
}

/// The edits the matrix adds to the table's: the rows a body's motion is read
/// from, a shape reference taken off and, where the tier has them, a child.
pub(super) fn motion_edits() -> Vec<Edit> {
    let edits: Vec<Edit> = vec![
        ("velocity", |w, f| velocity(w, f.passenger, 0.5, 0.)),
        ("force", |w, f| push(w, f.passenger)),
        ("torque", |w, f| row::<Forces>(w, f.passenger, torque)),
        ("spin", |w, f| row::<Velocity>(w, f.passenger, spin)),
        ("transform", |w, f| {
            game_row::<Transform>(w, f.passenger, |t| t.0.translation.x += 0.25)
        }),
        ("shape_ref", |w, f| {
            w.remove::<ShapeRef>(f.hull);
        }),
    ];
    // Each typed case acts on a body that exists before the edit, in the state
    // the phase leaves it (asleep or awake): in contact (the passenger, the
    // assembly), jointed (the bob), a compound and its child part (the
    // assembly), kinematic (the support where the sequence prescribes), static
    // (the hull); and asserts its result, accepted or refused by name.
    let authoring: [Edit; 14] = [
        ("authored_body", |w, _| {
            assert!(authored_body(w).is_ok(), "a valid assembly is accepted");
        }),
        ("authored_shape", |w, f| {
            let expect = alive_root(w, f.assembly);
            checked(w, f.assembly, expect, |w| {
                replace_shape(
                    w,
                    f.assembly,
                    0,
                    BodyShape::new(circle(0.25)),
                    BodyMass::Density(0.75),
                )
            });
        }),
        ("authored_motion", |w, f| {
            let expect = alive_root(w, f.passenger);
            checked(w, f.passenger, expect, |w| {
                set_motion(w, f.passenger, Motion::Static)
            });
        }),
        ("authored_removal", |w, f| {
            let expect = alive_root(w, f.bob);
            checked(w, f.bob, expect, |w| remove_body(w, f.bob));
        }),
        ("force_at_centre", |w, f| {
            let expect = load(w, f.passenger);
            checked(w, f.passenger, expect, |w| {
                authored_force(w, f.passenger, false)
            });
        }),
        ("force_at_point", |w, f| {
            let expect = load(w, f.assembly);
            checked(w, f.assembly, expect, |w| {
                authored_force(w, f.assembly, true)
            });
        }),
        ("impulse_at_centre", |w, f| {
            let expect = load(w, f.bob);
            checked(w, f.bob, expect, |w| authored_impulse(w, f.bob, false));
        }),
        ("impulse_at_point", |w, f| {
            // A compound's child part is not a body root.
            let part = body_parts(w, f.assembly).last().unwrap_or(f.assembly);
            let expect = load(w, part);
            checked(w, part, expect, |w| authored_impulse(w, part, true));
        }),
        ("authored_torque", |w, f| {
            // A static body takes no load.
            let expect = load(w, f.hull);
            checked(w, f.hull, expect, |w| authored_torque(w, f.hull));
        }),
        ("prescribed_pose_target", |w, f| {
            let expect = prescription(w, f.support);
            let mut pose = w
                .get::<Transform>(f.support)
                .map_or(Pose::IDENTITY, |row| row.0);
            pose.translation.y += 0.125;
            checked(w, f.support, expect, |w| {
                move_kinematic(w, f.support, KinematicMotion::Pose(pose))
            });
        }),
        ("prescribed_velocity_target", |w, f| {
            let expect = prescription(w, f.support);
            checked(w, f.support, expect, |w| prescribed_velocity(w, f.support));
        }),
        ("prescribed_hold_target", |w, f| {
            let expect = prescription(w, f.support);
            let pose = w
                .get::<Transform>(f.support)
                .map_or(Pose::IDENTITY, |row| row.0);
            checked(w, f.support, expect, |w| {
                move_kinematic(w, f.support, KinematicMotion::Pose(pose))
            });
        }),
        ("refused_pose_target", |w, f| {
            let bad = Pose {
                scale: Vec3::splat(2.),
                ..Pose::IDENTITY
            };
            let expect = prescription(w, f.support).and(Err(StepError::Invalid("rigid pose")));
            checked(w, f.support, expect, |w| {
                move_kinematic(w, f.support, KinematicMotion::Pose(bad))
            });
        }),
        ("refused_authored_body", |w, _| {
            assert_eq!(
                spawn_body(
                    w,
                    BodyDef::new(Motion::Dynamic, Pose::IDENTITY),
                    &[BodyShape::new(circle(-1.))]
                ),
                Err(StepError::Invalid("body shape"))
            );
        }),
    ];
    let children = CHILDREN.then_some(("child_collider", child as fn(&mut World, &Fixture)));
    let prism: Edit = ("prism_replace_part", |w, f| replace_convex_part(w, f, 1));
    let hull: Edit = ("point_hull_replace_part", |w, f| {
        replace_convex_part(w, f, 2)
    });
    edits
        .into_iter()
        .chain(children)
        .chain(authoring)
        .chain(PRISM.then_some(prism))
        .chain(POINT_HULL.then_some(hull))
        .collect()
}

fn replace_convex_part(w: &mut World, f: &Fixture, ordinal: u32) {
    let expect = alive_root(w, f.assembly);
    checked(w, f.assembly, expect, |w| {
        let result = replace_shape(
            w,
            f.assembly,
            0,
            BodyShape::new(ShapeSource::convex(ordinal)),
            BodyMass::Density(1.),
        );
        if result.is_ok() {
            let part = body_parts(w, f.assembly).next().unwrap();
            assert_eq!(w.require::<ShapeRef>(part).ordinal, ordinal);
        }
        result
    });
}

/// A box collider joins the passenger as its child.
fn child(w: &mut World, f: &Fixture) {
    let at = Pose {
        translation: Vec3::new(1., 0., 0.),
        ..Pose::IDENTITY
    };
    let child = w.spawn((Transform(at), Collider::new(block(0.25, 0.25))));
    w.set_parent(child, Some(f.passenger)).unwrap();
}

fn authored_body(w: &mut World) -> Result<Entity, StepError> {
    let pose = Pose {
        translation: Vec3::new(0., 5., 0.),
        ..Pose::IDENTITY
    };
    let mut def = BodyDef::new(Motion::Dynamic, pose);
    def.sleep_allowed = false;
    spawn_body(w, def, &[BodyShape::new(circle(0.5))])
}
