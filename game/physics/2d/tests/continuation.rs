mod common;
use common::*;
#[test]
fn drop_settle_and_reload() {
    let mut sim = scene();
    let e = sim.edit(|w| {
        floor(w);
        body(w, 0., 3., 2, block(0.5, 0.5))
    });
    sim.step(240);
    sim.edit(|w| {
        assert!((w.require::<Transform>(e).0.translation.y - 0.5).abs() < 0.02);
        assert_eq!(w.require::<Velocity2D>(e).flags, FLAG_ASLEEP);
    });
    let mut loaded = Sim::load::<Scene>(&sim.save()).unwrap();
    sim.step(2);
    loaded.step(2);
    assert_eq!(loaded.save(), sim.save());
}
#[test]
fn checkpoint_fork_and_reload_match_active_seeds() {
    let mut sim = scene();
    let (_, b) = sim.edit(|w| stack(w, 1, 10, false));
    sim.hold_confirmation();
    sim.step(9);
    sim.edit(|w| {
        use exact_game_core::{Capability, Cost};
        let cap = w.capability::<Physics2D>();
        assert!(matches!(cap.checkpoint_cost(), Cost::Bytes(0)));
        let mut writer = exact_game_data::Writer::new();
        cap.save(&mut writer);
        assert!(writer.into_bytes().is_empty());
    });
    let cp = sim.checkpoint();
    let mut fork = sim
        .fork(exact_game_core::ForkBudget {
            ticks: 64,
            bytes: 0,
        })
        .unwrap();
    let mut load = Sim::load::<Scene>(&sim.save()).unwrap();
    for i in 0..40 {
        sim.step(1);
        fork.step(1);
        load.step(1);
        assert_eq!(sim.hash(), fork.hash(), "fork tick {i}");
        assert_eq!(sim.save(), load.save(), "load tick {i}");
    }
    fork.edit(|w| velocity(w, b[0], 10., 0.));
    assert_ne!(fork.hash(), sim.hash());
    let end = sim.save();
    sim.restore(&cp).unwrap();
    sim.step(40);
    assert_eq!(sim.save(), end);
}
#[test]
fn rollback_33_boundaries() {
    use exact_game_replay::Rollback;
    let mut sim = scene();
    sim.edit(|w| stack(w, 2, 10, false));
    use exact_game_core::{Player, Tick};
    use exact_game_replay::Frame;
    let command = Frame::Player {
        ordinal: 256,
        tick: Tick(0),
        player: Player(0),
        events: vec![exact_game_core::InputEvent {
            at: Tick(0),
            player: Player(0),
            kind: exact_game_core::InputKind::Pressed("jump".into()),
        }],
    };
    let mut uninterrupted = Rollback::with_window(Sim::load::<Scene>(&sim.save()).unwrap(), 32);
    let mut rb = Rollback::with_window(sim, 32);
    let mut copied = 0;
    for tick in 0..32 {
        let report = rb.advance([]).unwrap();
        copied += report.bytes_copied;
        assert!(report.pages_copied <= 12 && report.bytes_copied <= 1 << 20);
        uninterrupted
            .advance((tick == 0).then_some(command.clone()))
            .unwrap();
    }
    let replay = rb.receive(command).unwrap();
    assert_eq!(replay.resimulated_ticks, 32);
    assert_eq!(rb.sim().save(), uninterrupted.sim().save());
    assert!(copied <= 32 << 20);
}
#[test]
fn seeded_dropping_warm_start_changes_continuation() {
    let mut sim = scene();
    sim.edit(|w| stack(w, 1, 10, false));
    sim.step(10);
    let mut mutant = Sim::load::<Scene>(&sim.save()).unwrap();
    mutant.edit(|w| {
        let keys: Vec<_> = w
            .resource::<ManifoldImpulses2D>()
            .0
            .iter()
            .map(|(k, _)| *k)
            .collect();
        for k in keys {
            w.resource_mut::<ManifoldImpulses2D>()
                .0
                .insert(k, ManifoldImpulse2D::default());
        }
    });
    sim.step(1);
    mutant.step(1);
    assert_ne!(sim.hash(), mutant.hash());
}
#[test]
fn broadphase_insert_move_fork_restore_despawn() {
    let mut sim = scene();
    sim.hold_confirmation();
    let e = sim.edit(|w| {
        floor(w);
        body(w, 0., 1., 2, block(0.5, 0.5))
    });
    sim.step(1);
    let cp = sim.checkpoint();
    sim.edit(|w| {
        assert!(rebuilt_equals(w));
        velocity(w, e, 0., -50.);
        assert!(rebuilt_equals(w));
    });
    sim.step(1);
    let mut fork = sim
        .fork(exact_game_core::ForkBudget { bytes: 0, ticks: 3 })
        .unwrap();
    fork.edit(|w| assert!(rebuilt_equals(w)));
    sim.edit(|w| {
        w.despawn(e);
        assert!(rebuilt_equals(w));
        body(w, 0., 0., 2, circle(1.));
        assert!(rebuilt_equals(w));
    });
    sim.restore(&cp).unwrap();
    sim.edit(|w| assert!(rebuilt_equals(w)));
}
#[test]
fn refusal_after_target_and_solve_is_atomic() {
    let mut sim = scene();
    let (wall, ball) = sim.edit(|w| {
        no_gravity(w);
        let a = body(w, 0., 0., 1, block(1., 1.));
        let b = body(w, 2., 0., 2, circle(1.));
        (a, b)
    });
    sim.step(1);
    sim.edit(|w| {
        let mut pose = w.require::<Transform>(wall).0;
        pose.translation.x = 1.;
        w.insert(wall, KinematicTarget { active: 1, pose });
        velocity(w, ball, -2., 0.);
        w.resource_mut::<Limits>().max_manifolds = 0;
    });
    let save = sim.save();
    let tick = sim.tick();
    let cp = sim.checkpoint();
    sim.reset_counters();
    let result = sim.edit(step);
    assert!(matches!(
        result,
        Err(StepError::Capacity {
            field: "manifolds",
            ..
        })
    ));
    assert_eq!(sim.tick(), tick);
    assert_eq!(sim.save(), save);
    assert_eq!(sim.counters().pages_copied(), 0);
    drop(cp);
}

#[test]
fn refused_tick_retries_identically_after_budget_is_repaired() {
    let mut reference = scene();
    let bodies = reference.edit(|w| stack(w, 1, 3, false)).1;
    reference.step(180);
    let mut retry = Sim::load::<Scene>(&reference.save()).unwrap();
    for sim in [&mut reference, &mut retry] {
        sim.step(1);
        sim.edit(|w| velocity(w, bodies[2], -8., 0.));
    }
    retry.edit(|w| w.resource_mut::<Limits>().max_constraint_rows = 0);
    assert!(retry.edit(step).is_err());
    retry.edit(|w| w.insert_resource(limits()));
    for _ in 0..10 {
        reference.step(1);
        retry.step(1);
        assert_eq!(reference.save(), retry.save());
    }
}

#[test]
fn deleting_endpoint_despawns_joint_and_frees_incidence() {
    let mut sim = scene();
    let (end, joint) = sim.edit(|w| {
        no_gravity(w);
        let a = body(w, 0., 0., 0, circle(0.1));
        let b = body(w, 2., 0., 2, circle(0.1));
        let e = w.spawn(());
        set(
            w,
            e,
            Joint2D {
                endpoints: [a, b].map(EntityKey::from_entity),
                rest_length: 2.,
                ..Default::default()
            },
        );
        (b, e)
    });
    sim.step(1);
    sim.edit(|w| {
        w.despawn(end);
    });
    sim.step(1);
    assert!(!sim.world().alive(joint));
    sim.edit(|w| w.resource_mut::<Limits>().max_joints = 0);
    assert!(sim.edit(step).is_ok());
}

#[test]
fn replacing_a_referenced_shape_matches_reload() {
    use exact_game_math::Vec2;
    let table = |half: f32| {
        Shapes2D::seal(
            vec![vec![
                Vec2::new(-half, -half),
                Vec2::new(half, -half),
                Vec2::new(half, half),
                Vec2::new(-half, half),
            ]],
            vec![],
        )
        .unwrap()
    };
    let mut live = scene();
    live.edit(|w| {
        no_gravity(w);
        w.insert_resource(table(0.25));
        let support = body(w, 0., 0., 0, circle(0.25));
        w.insert(
            support,
            ShapeRef {
                table_kind: 1,
                ordinal: 0,
            },
        );
        let passenger = body(w, 1.1, 0., 2, circle(0.25));
        set(
            w,
            passenger,
            Velocity2D {
                flags: FLAG_ASLEEP,
                quiet_ticks: 30,
                ..Default::default()
            },
        );
    });
    live.step(1);
    assert!(live.world().resource::<TouchingSet>().0.is_empty());
    live.edit(|w| w.insert_resource(table(1.)));
    let mut loaded = Sim::load::<Scene>(&live.save()).unwrap();
    live.step(1);
    loaded.step(1);
    assert!(!loaded.world().resource::<TouchingSet>().0.is_empty());
    assert_eq!(live.hash(), loaded.hash());
}

#[test]
fn seeded_out_of_range_saved_pair_is_refused() {
    let low = EntityKey {
        index: 1,
        generation: 0,
    };
    let high = EntityKey {
        index: 128,
        generation: 0,
    };
    let pair = Pair::new(low, high).unwrap();
    for touching in [true, false] {
        let mut sim = scene();
        sim.step(1);
        sim.edit(|w| {
            w.resource_mut::<Limits>().max_entity_slots = 8;
            if touching {
                w.resource_mut::<TouchingSet>().0.insert(pair, ());
            } else {
                w.resource_mut::<ManifoldMetas2D>().0.insert(
                    ManifoldKey {
                        low,
                        high,
                        ..Default::default()
                    },
                    ManifoldMeta2D::default(),
                );
            }
        });
        let save = sim.save();
        let mut loaded = Sim::load::<Scene>(&save).unwrap();
        for world in [&mut loaded, &mut sim] {
            assert_eq!(
                world
                    .edit(step)
                    .expect_err("out-of-range saved pair was admitted"),
                StepError::Capacity {
                    field: "saved pair endpoint slots",
                    required: 129,
                    limit: 8,
                },
            );
            assert_eq!(world.save(), save);
        }
    }
}

#[test]
fn seeded_decoded_chain_with_two_vertices_is_refused() {
    use exact_game_data::{Data, DecodeError, Writer};
    use exact_game_math::Vec2;
    let mut bytes = Writer::new();
    Vec::<Vec<Vec2>>::new().encode(&mut bytes);
    vec![vec![Vec2::ZERO, Vec2::X]].encode(&mut bytes);
    assert!(matches!(
        exact_game_data::decode::<Shapes2D>(&bytes.into_bytes()),
        Err(DecodeError::Invalid {
            what: "shape vertices",
            ..
        })
    ));
    let mut bytes = Writer::new();
    vec![vec![Vec2::ZERO, Vec2::Y, Vec2::X]].encode(&mut bytes);
    Vec::<Vec<Vec2>>::new().encode(&mut bytes);
    assert!(matches!(
        exact_game_data::decode::<Shapes2D>(&bytes.into_bytes()),
        Err(DecodeError::Invalid {
            what: "convex winding",
            ..
        })
    ));
}

#[test]
fn lowered_slot_limit_charges_live_rows_after_despawn() {
    let mut live = scene();
    let high = live.edit(|w| {
        no_gravity(w);
        body(w, 0., 0., 2, circle(0.1));
        for _ in 0..64 {
            w.spawn(());
        }
        body(w, 10., 0., 2, circle(0.1))
    });
    live.step(1);
    live.edit(|w| {
        w.despawn(high);
        w.resource_mut::<Limits>().max_entity_slots = 4;
    });
    let mut loaded = Sim::load::<Scene>(&live.save()).unwrap();
    loaded.edit(step).expect("canonical rows fit");
    live.edit(step)
        .expect("cached holes must not consume capacity");
    assert_eq!(live.save(), loaded.save());
}

#[test]
fn pending_gravity_edit_wakes_after_reload() {
    let mut live = scene();
    let e = live.edit(|w| {
        no_gravity(w);
        let e = body(w, 0., 1., 2, circle(0.25));
        set(
            w,
            e,
            Velocity2D {
                flags: FLAG_ASLEEP,
                quiet_ticks: 30,
                ..Default::default()
            },
        );
        e
    });
    live.step(1);
    assert_eq!(
        live.world().get::<Velocity2D>(e).unwrap().flags,
        FLAG_ASLEEP
    );
    live.edit(|w| {
        w.insert_resource(Gravity2D {
            acceleration: [0., -1.],
        })
    });
    live.edit(|w| w.resource_mut::<Limits>().max_scratch_bytes = 0);
    let refused = live.save();
    assert!(matches!(live.edit(step), Err(StepError::Capacity { .. })));
    assert_eq!(live.save(), refused);
    live.edit(|w| w.insert_resource(limits()));
    let mut loaded = Sim::load::<Scene>(&live.save()).unwrap();
    live.step(1);
    loaded.step(1);
    assert!(live.world().get::<Velocity2D>(e).unwrap().linear[1] < 0.);
    assert_eq!(live.hash(), loaded.hash());
}

#[test]
fn pending_substep_edit_drops_warm_seeds_after_reload() {
    let mut live = scene();
    live.edit(|w| stack(w, 1, 3, false));
    live.step(8);
    let impulses = live.world().resource::<ManifoldImpulses2D>();
    assert!(impulses
        .0
        .iter()
        .any(|(_, impulse)| *impulse != ManifoldImpulse2D::default()));
    drop(impulses);
    live.edit(|w| w.resource_mut::<PhysicsConfig>().substeps = 3);
    let edited = live.save();
    let mut loaded = Sim::load::<Scene>(&edited).unwrap();
    let mut cleared = Sim::load::<Scene>(&edited).unwrap();
    cleared.edit(|w| {
        let mut impulses = w.resource_mut::<ManifoldImpulses2D>();
        let keys: Vec<_> = impulses.0.iter().map(|(k, _)| *k).collect();
        for k in keys {
            impulses.0.insert(k, ManifoldImpulse2D::default());
        }
    });
    for sim in [&mut live, &mut loaded, &mut cleared] {
        sim.step(1);
    }
    assert_eq!(live.save(), loaded.save());
    assert_eq!(loaded.save(), cleared.save());
}

#[test]
fn seeded_saved_self_pair_is_refused_before_publication() {
    let mut sim = scene();
    sim.edit(|w| {
        no_gravity(w);
        let endpoint = body(w, 0., 0., MotionKind::DYNAMIC, circle(0.25));
        w.remove::<Collider>(endpoint);
        let key = EntityKey::from_entity(endpoint);
        w.resource_mut::<TouchingSet>().0.insert(
            Pair {
                low: key,
                high: key,
            },
            (),
        );
    });
    let before = sim.save();
    let mut loaded = Sim::load::<Scene>(&before).unwrap();
    assert_eq!(
        loaded.edit(step).unwrap_err(),
        StepError::Invalid("saved pair endpoints")
    );
    assert_eq!(loaded.save(), before);
}

#[test]
fn sealed_planar_geometry_decodes_fields_in_saved_order() {
    use exact_game_core::Data;
    use exact_game_data::{encode, Reader, Wire};
    use exact_game_math::Vec2;

    #[derive(Clone, Data)]
    #[data(name = "exact.physics.shapes_2d")]
    struct Earlier {
        #[data(tag = 1)]
        chains: exact_game_data::Shared<Vec<Vec<Vec2>>>,
        #[data(tag = 0)]
        polygons: exact_game_data::Shared<Vec<Vec<Vec2>>>,
    }
    let old = Earlier {
        chains: exact_game_data::Shared::new(vec![vec![
            Vec2::ZERO,
            Vec2::X,
            Vec2::X * 2.,
            Vec2::X * 3.,
        ]]),
        polygons: exact_game_data::Shared::new(vec![vec![Vec2::ZERO, Vec2::X, Vec2::Y]]),
    };
    let bytes = encode(&old);
    let mut wire = Wire::default();
    Earlier::shape()
        .evolved(&Shapes2D::shape(), 0, &mut wire)
        .unwrap();
    let expected = Shapes2D::seal((*old.polygons).clone(), (*old.chains).clone()).unwrap();
    assert_eq!(
        Shapes2D::decode(&mut Reader::evolving(&bytes, &wire)).unwrap(),
        expected
    );
}

#[test]
fn planar_shapes_are_a_saved_field() {
    #[derive(Clone, exact_game_core::Data)]
    #[data(name = "fixture.planar_shape_field")]
    struct ShapeField {
        table: Shapes2D,
    }
    let field = ShapeField {
        table: Shapes2D::seal(vec![], vec![]).unwrap(),
    };
    let bytes = exact_game_data::encode(&field);
    assert_eq!(
        exact_game_data::decode::<ShapeField>(&bytes).unwrap().table,
        field.table
    );
}

#[path = "shared/edited_boundary.rs"]
mod edited_boundary;

mod edit_tier {
    use super::*;
    use exact_game_math::Vec2;

    pub const TIER: &str = "planar";
    pub type Joint = Joint2D;
    pub type JointImpulse = JointImpulse2D;
    pub type Mass = MassProps2D;
    pub type Rigid = RigidBody2D;
    pub type Velocity = Velocity2D;

    pub fn gravity(w: &mut World) {
        w.insert_resource(Gravity2D {
            acceleration: [0., -10.],
        });
    }

    pub fn table(w: &mut World, half: f32) {
        let vertices = [(-half, -half), (half, -half), (half, half), (-half, half)]
            .map(|(x, y)| Vec2::new(x, y));
        w.insert_resource(Shapes2D::seal(vec![vertices.to_vec()], vec![]).unwrap());
    }
}
