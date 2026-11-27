use exact_game_core::{
    data::{DecodeError, Reader, Writer},
    engine::{self, EngineKey},
    Capability, Cost, Game, Identity, Input, Sim, World,
};
use exact_game_physics_core::*;
use std::any::Any;

struct Owner(EngineKey);
fn make(key: EngineKey) -> Box<dyn Capability> {
    Box::new(Owner(key))
}
impl Capability for Owner {
    fn name(&self) -> &'static str {
        "physics-test"
    }
    fn checkpoint(&self) -> Box<dyn Any> {
        Box::new(())
    }
    fn restore(&mut self, mark: &dyn Any) {
        assert!(mark.is::<()>());
    }
    fn save(&self, _: &mut Writer) {}
    fn load(&mut self, _: &mut Reader) -> Result<(), DecodeError> {
        Ok(())
    }
    fn checkpoint_cost(&self) -> Cost {
        Cost::Bytes(0)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

struct Scene<const DIMENSION: u8>;
impl<const D: u8> Game for Scene<D> {
    type Args = ();
    fn registration() -> Registration {
        match D {
            2 => register_2d(Registration::new(), make),
            3 => register_3d(Registration::new(), make),
            _ => register_3d(register_2d(Registration::new(), make), make),
        }
    }

    fn setup(w: &mut World, _: &()) {
        w.insert_resource(PhysicsConfig::default());
        w.insert_resource(Limits::default());
        w.insert_resource(RebuildState::default());
        w.insert_resource(SolverDiagnostics::default());
        w.insert_resource(PublishedContacts::default());
        w.insert_resource(Impacts::default());
        w.insert_resource(TouchingSet::default());
        w.insert_resource(BaselineTouchingSet::default());
        if D == 2 {
            w.insert_resource(ManifoldMetas2D::default());
            w.insert_resource(ManifoldImpulses2D::default());
            w.insert_resource(Gravity2D::default());
        } else {
            w.insert_resource(ManifoldMetas3D::default());
            w.insert_resource(ManifoldImpulses3D::default());
            w.insert_resource(Gravity3D::default());
        }
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
}

fn continuation<const D: u8>() {
    let mut sim = Sim::new::<Scene<D>>((), 0, Identity::default()).unwrap();
    sim.hold_confirmation();
    sim.step(1);
    let checkpoint = sim.checkpoint();
    let before = sim.save();
    sim.edit(|w| {
        let engine_key = w.capability::<Owner>().0;
        let a = w.spawn((Material::default(), KinematicTarget::default()));
        let b = w.spawn((ShapeRef {
            table_kind: 2,
            ordinal: 5,
        },));
        let low = EntityKey::from_entity(a);
        let high = EntityKey::from_entity(b);
        let key = ManifoldKey {
            low,
            high,
            low_subshape: 3,
            high_subshape: 2,
        };
        if D == 2 {
            engine::insert(
                w,
                &engine_key,
                a,
                Velocity2D {
                    linear: [2., -1.],
                    ..Default::default()
                },
            );
            let meta = ManifoldMeta2D {
                normal: [0., 1.],
                count: 1,
                features: [[1, 3], [0; 2]],
                ..Default::default()
            };
            w.resource_mut::<ManifoldMetas2D>().0.insert(key, meta);
            w.resource_mut::<ManifoldImpulses2D>().0.insert(
                key,
                ManifoldImpulse2D {
                    jn: [1., 0.],
                    jt: [-0.25, 0.],
                },
            );
        } else {
            engine::insert(
                w,
                &engine_key,
                a,
                Velocity3D {
                    linear: [1., 0., -3.],
                    ..Default::default()
                },
            );
            let meta = ManifoldMeta3D {
                normal: [0., 1., 0.],
                count: 1,
                ..Default::default()
            };
            w.resource_mut::<ManifoldMetas3D>().0.insert(key, meta);
            w.resource_mut::<ManifoldImpulses3D>().0.insert(
                key,
                ManifoldImpulse3D {
                    jt2: [-0.25, 0., 0., 0.],
                    ..Default::default()
                },
            );
        }
        w.resource_mut::<BaselineTouchingSet>()
            .0
            .insert(Pair::new(low, high).unwrap(), ());
        w.insert_resource(PublishedContacts(Contacts::new(vec![Contact::new(
            a,
            b,
            Phase::Ended,
        )])));
        w.insert_resource(RebuildState {
            pending: 1,
            upper_key: high,
            cursor: key,
            ..Default::default()
        });
        w.insert_resource(
            Impacts::new(vec![Impact {
                low,
                high,
                impulse: 2.,
                normal: [1., 0., 0.],
                ..Default::default()
            }])
            .unwrap(),
        );
    });
    let after = sim.save();
    assert_ne!(before, after);
    let loaded = Sim::load::<Scene<D>>(&after).unwrap();
    assert_eq!(sim.hash_uncached(), sim.hash());
    assert_eq!(loaded.hash(), sim.hash());
    assert_eq!(loaded.save(), after);
    let mut fork = sim.checkpoint().open();
    fork.edit(|w| w.insert_resource(Impacts::default()));
    assert_ne!(fork.hash(), sim.hash());
    sim.restore(&checkpoint).unwrap();
    assert_eq!(sim.save(), before);
}

#[test]
fn planar_schema_continues_through_save_fork_and_restore() {
    continuation::<2>();
}

#[test]
fn spatial_schema_continues_through_save_fork_and_restore() {
    continuation::<3>();
}

#[test]
fn seeded_dual_dimension_registration_is_refused() {
    assert!(matches!(
        Sim::new::<Scene<0>>((), 0, Identity::default()),
        Err(exact_game_core::SimError::DuplicateList { .. })
    ));
}
