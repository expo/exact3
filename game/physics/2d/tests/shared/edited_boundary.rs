use super::{common::*, edit_tier::*};

struct Fixture {
    support: Entity,
    passenger: Entity,
    joint: Entity,
    anchor: Entity,
    bob: Entity,
}

impl Fixture {
    fn new(w: &mut World, kinematic: bool) -> Self {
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
        body(w, 9.1, 5., MotionKind::DYNAMIC, circle(0.25));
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
        }
    }
}

fn distance(a: Entity, b: Entity) -> Joint {
    Joint {
        endpoints: [a, b].map(EntityKey::from_entity),
        rest_length: 1.75,
        hertz: 4.,
        damping_ratio: 0.7,
        ..Default::default()
    }
}

fn joint(w: &mut World, e: Entity, edit: impl FnOnce(&mut Joint)) {
    let mut row = *w.require::<Joint>(e);
    edit(&mut row);
    set(w, e, row);
}

fn collider(w: &mut World, e: Entity, edit: impl FnOnce(&mut Collider)) {
    let mut row = *w.require::<Collider>(e);
    edit(&mut row);
    w.insert(e, row);
}

#[test]
fn pending_edits_compare_live_and_reloaded_next_steps() {
    type Edit = (&'static str, fn(&mut World, &Fixture));
    let edits: &[Edit] = &[
        ("settings", |w, _| gravity(w)),
        ("joint_anchors", |w, f| {
            joint(w, f.joint, |j| j.anchors[1][1] = 0.25)
        }),
        ("joint_length", |w, f| {
            joint(w, f.joint, |j| j.rest_length = 1.5)
        }),
        ("joint_frequency", |w, f| {
            joint(w, f.joint, |j| j.hertz = 8.)
        }),
        ("shape_table", |w, _| table(w, 1.)),
        ("collider_shape", |w, f| {
            collider(w, f.support, |c| c.shape = block(2., 0.6))
        }),
        ("collider_material", |w, f| {
            w.insert(
                f.support,
                Material {
                    friction: 0.8,
                    restitution: 0.,
                },
            )
        }),
        ("collider_filter", |w, f| {
            collider(w, f.support, |c| c.touches = 0)
        }),
        ("body_mass", |w, f| {
            let mut mass = *w.require::<Mass>(f.passenger);
            mass.inv_mass = 0.25;
            set(w, f.passenger, mass);
        }),
        ("body_type", |w, f| {
            let mut rigid = *w.require::<Rigid>(f.support);
            rigid.motion_kind = MotionKind::KINEMATIC;
            set(w, f.support, rigid);
        }),
        ("kinematic_target", |w, f| {
            let mut pose = w.require::<Transform>(f.support).0;
            pose.translation.y += 0.125;
            w.insert(f.support, KinematicTarget { pose, active: 1 });
        }),
        ("inactive_target", |w, f| {
            w.insert(f.support, KinematicTarget::default());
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
    ];

    let mut unexpected = Vec::new();
    for &(name, edit) in edits {
        for asleep in [false, true] {
            let mut live = scene();
            let fixture = live.edit(|w| {
                let mut config = w.resource_mut::<PhysicsConfig>();
                config.quiet_ticks = if asleep { 2 } else { u16::MAX.into() };
                drop(config);
                Fixture::new(w, name.ends_with("_target"))
            });
            live.step(4);
            for e in [fixture.passenger, fixture.bob] {
                let flags = live.world().get::<Velocity>(e).unwrap().flags;
                assert_eq!(flags & FLAG_ASLEEP != 0, asleep, "{name} start");
            }
            assert!(!live.world().resource::<TouchingSet>().0.is_empty());
            let seed = *live.world().get::<JointImpulse>(fixture.joint).unwrap();
            assert_ne!(seed.impulse, 0., "{name} joint carries a saved impulse");
            live.edit(|w| edit(w, &fixture));
            let mut loaded = Sim::load::<Scene>(&live.save()).unwrap();
            live.step(1);
            loaded.step(1);
            let equal = live.hash() == loaded.hash();
            let state = if asleep { "asleep" } else { "awake" };
            let id = format!("{name}_{state}");
            let declared = include_str!("../../../awaited.toml").lines().any(|line| {
                [id.clone(), format!("{TIER}_{id}")].iter().any(|key| {
                    line.strip_prefix(key.as_str())
                        .is_some_and(|rest| rest.starts_with(" = "))
                })
            });
            println!(
                "{TIER}_{id} {} {:#018x} {:#018x}",
                if equal { "matches" } else { "diverges" },
                live.hash(),
                loaded.hash()
            );
            if equal == declared {
                unexpected.push(format!("{TIER}_{id}"));
            }
        }
    }
    assert!(
        unexpected.is_empty(),
        "continuation differs from the awaited record: {unexpected:?}"
    );
}
