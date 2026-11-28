use exact_game_physics_2d as physics;
#[path = "../../core/tests/shared/authoring.rs"]
mod authoring;

type Vector = exact_game_math::Vec2;
type Velocity = physics::Velocity2D;
type Mass = physics::MassProps2D;
const TURN: f32 = 1.;
const NO_TURN: f32 = 0.;
const UNIT_BALL_MASS: f32 = 0.25 * std::f32::consts::PI;

fn inverse_inertia(mass: Mass) -> f32 {
    mass.inv_inertia
}

const BALL_INERTIA_FACTOR: f32 = 0.125;

fn spin(v: Velocity) -> f32 {
    v.angular
}

type RigidBody = physics::RigidBody2D;

fn spin_rate(rate: f32) -> f32 {
    rate
}

/// The planar tier takes mass from density at a power-of-two scale: a circle
/// and a box of radius 1e-10 at density 1e20, and a circle of radius 1/8 at
/// density 2^127, keep their closed forms, and an ordinary circle keeps its
/// bits.
#[test]
fn density_mass_of_tiny_dense_solids_is_representable() {
    use exact_game_collide::Shape;
    use exact_game_core::{Game, Identity, Input, Sim, World};
    use physics::*;
    struct Tiny;
    impl Game for Tiny {
        type Args = ();
        fn registration() -> Registration {
            register(Registration::new())
        }
        fn setup(w: &mut World, _: &()) {
            initialize(w, None);
        }
        fn tick(_: &mut World, _: &Input, _: &()) {}
    }
    let mut sim = Sim::new::<Tiny>((), 0, Identity::default()).unwrap();
    sim.edit(|w| {
        let close = |a: f32, b: f64| ((f64::from(a) - b) / b).abs() < 1e-5;
        let pi = std::f64::consts::PI;
        let r = 1e-10f64;
        for (shape, area, inertia) in [
            (Shape::Sphere { radius: 1e-10 }, pi * r * r, 0.5 * r * r),
            (
                Shape::Box {
                    half: exact_game_math::Vec3::new(1e-10, 1e-10, 1.),
                },
                4. * r * r,
                (8. * r * r) / 12.,
            ),
        ] {
            let mut def = BodyDef::new(Motion::Dynamic, exact_game_math::Pose::IDENTITY);
            def.mass = BodyMass::Density(1e20);
            let root = spawn_body(w, def, &[BodyShape::new(shape)]).expect("representable");
            let mass = *w.get::<MassProps2D>(root).unwrap();
            let m = 1e20 * area;
            assert!(close(mass.inv_mass, 1. / m), "{shape:?} {mass:?}");
            assert!(
                close(mass.inv_inertia, 1. / (m * inertia)),
                "{shape:?} {mass:?}"
            );
        }
        // A circle of radius 1/8 at density 2^127: its mass and inertia and
        // their reciprocals are finite, though the density times the unit
        // circle's area is not in binary32.
        let mut def = BodyDef::new(Motion::Dynamic, exact_game_math::Pose::IDENTITY);
        def.mass = BodyMass::Density(2f32.powi(127));
        let dense = spawn_body(w, def, &[BodyShape::new(Shape::Sphere { radius: 0.125 })])
            .expect("representable");
        let dense = *w.get::<MassProps2D>(dense).unwrap();
        let (m, r) = (2f64.powi(127) * pi / 64., 0.125f64);
        assert!(close(dense.inv_mass, 1. / m), "{dense:?}");
        assert!(
            close(dense.inv_inertia, 1. / (m * 0.5 * r * r)),
            "{dense:?}"
        );
        let unit = spawn_body(
            w,
            BodyDef::new(Motion::Dynamic, exact_game_math::Pose::IDENTITY),
            &[BodyShape::new(Shape::Sphere { radius: 0.5 })],
        )
        .unwrap();
        let unit = *w.get::<MassProps2D>(unit).unwrap();
        assert_eq!(unit.inv_mass, (std::f32::consts::PI * 0.25).recip());
    });
}
