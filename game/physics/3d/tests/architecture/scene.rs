#[path = "added_shapes.rs"]
pub mod added_shapes;
#[path = "../common/mod.rs"]
mod common;
#[path = "../common/field.rs"]
mod field;
#[path = "packs.rs"]
pub mod packs;
#[path = "swept.rs"]
pub mod swept;
#[path = "../../../core/tests/shared/trace_query.rs"]
mod trace_query;
use common::*;
use exact_game_data::Hasher;

pub fn digest() -> u64 {
    let normal = trace(None, None);
    let mutated = trace(Some(8.), None);
    assert_ne!(
        normal, mutated,
        "contact hertz must change the sampled trace"
    );
    normal
}

fn trace(hertz_mutation: Option<f32>, mut answers: Option<&mut Hasher>) -> u64 {
    let mut sim = scene();
    let sleeper = sim.edit(|w| {
        floor(w);
        let sleeper = body(w, 0., 0.5, MotionKind::DYNAMIC, block(0.5, 0.5));
        body(w, 1.125, 1.125, MotionKind::DYNAMIC, circle(0.5));
        body(
            w,
            4.,
            2.,
            MotionKind::DYNAMIC,
            Shape::Capsule {
                radius: 0.25,
                half_height: 0.5,
            },
        );
        let hull = ConvexHull3D::seal(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z],
            vec![vec![0, 2, 1], vec![0, 1, 3], vec![0, 3, 2], vec![1, 2, 3]],
        )
        .unwrap();
        w.insert_resource(Shapes3D::seal(vec![hull], vec![]).unwrap());
        let convex = body(w, 7., 1.5, MotionKind::DYNAMIC, circle(1.));
        w.insert(
            convex,
            ShapeRef {
                table_kind: 1,
                ordinal: 0,
            },
        );

        let anchor = body(w, -6., 4., MotionKind::STATIC, circle(0.1));
        let bob = body(w, -6., 3., MotionKind::DYNAMIC, circle(0.25));
        velocity(w, bob, 0.75, 0.);
        let joint = w.spawn(());
        set(
            w,
            joint,
            Joint3D {
                endpoints: [anchor, bob].map(EntityKey::from_entity),
                rest_length: 1.,
                hertz: 4.,
                damping_ratio: 0.7,
                ..Default::default()
            },
        );
        sleeper
    });

    let mut digest = Hasher::new();
    for tick in 1..=300 {
        if tick == 121 {
            assert_eq!(
                sim.world().get::<Velocity3D>(sleeper).unwrap().flags,
                FLAG_ASLEEP
            );
            sim.edit(|w| {
                let projectile = body(w, -1.5, 0.5, MotionKind::DYNAMIC, circle(0.2));
                velocity(w, projectile, 90., 0.);
            });
        }
        if tick == 10 {
            if let Some(hertz) = hertz_mutation {
                let (config, accepted) = sim.edit(|w| {
                    let config = *w.resource::<PhysicsConfig>();
                    let accepted = w.resource::<SolverDiagnostics>().accepted_settings.unwrap();
                    write_hertz(w, hertz);
                    (config, accepted)
                });
                sim.step(1);
                sim.edit(|w| {
                    w.insert_resource(config);
                    w.resource_mut::<SolverDiagnostics>().accepted_settings = Some(accepted);
                });
            } else {
                sim.step(1);
            }
        } else {
            sim.step(1);
        }
        if tick == 121 {
            assert_eq!(sim.world().get::<Velocity3D>(sleeper).unwrap().flags, 0);
        }
        if tick % 10 == 0 {
            if let Some(answers) = answers.as_deref_mut() {
                trace_query::sample(&mut sim, answers);
            }
            digest.bytes(&sim.hash().to_le_bytes());
        }
    }
    digest.finish()
}

#[allow(dead_code)]
pub fn query_digest() -> u64 {
    let mut answers = Hasher::new();
    let fixed = trace(None, Some(&mut answers));
    assert_eq!(fixed, trace(None, None), "queries change the fixed trace");
    swept::query_trace(&mut answers, trace_query::sample);
    answers.finish()
}

// Keep the solver's settings receipt in sync so only the contact coefficients
// change during the mutated step, and restore both before hashing its output.
fn write_hertz(w: &mut World, hertz: f32) {
    w.resource_mut::<PhysicsConfig>().contact_hertz = hertz;
    w.resource_mut::<SolverDiagnostics>()
        .accepted_settings
        .as_mut()
        .unwrap()
        .config
        .contact_hertz = hertz;
}

pub use field::earlier_save;

#[path = "../../../sources/tests/terrain/continuation.rs"]
pub mod obstacles;
