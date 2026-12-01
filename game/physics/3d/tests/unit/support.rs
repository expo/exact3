//! Energy and position over ten seconds of swept support.
#[path = "../common/mod.rs"]
mod common;
use common::*;
use exact_game_math::Quat;
type Tier = Physics3D;
type Rigid = RigidBody3D;

fn gravity(w: &mut World) {
    w.insert_resource(Gravity3D {
        acceleration: [0., -10., 0.],
    });
}

fn kinetic(w: exact_game_core::Read<'_>, e: Entity) -> f32 {
    let v = w.require::<Velocity3D>(e);
    0.5 * (v.linear.iter().map(|x| x * x).sum::<f32>()
        + (v.angular.iter().map(|x| x * x).sum::<f32>()) / 6.)
}

#[path = "../../../core/tests/shared/energy.rs"]
mod energy;

type Velocity = Velocity3D;
fn speeds(v: &Velocity) -> (f32, f32) {
    (
        v.linear.iter().map(|x| x * x).sum::<f32>().sqrt(),
        v.angular.iter().map(|x| x * x).sum::<f32>().sqrt(),
    )
}
fn rolling_spin(v: &Velocity) -> f32 {
    v.angular[2]
}

fn rolling_mass(w: &mut World, e: Entity, radius: f32) {
    let inertia = 2.5 / (radius * radius);
    set(
        w,
        e,
        MassProps3D {
            inv_mass: 1.,
            inv_inertia: [inertia, inertia, inertia, 0., 0., 0.],
            ..Default::default()
        },
    );
}
const ROLL_FACTOR: f32 = 5. / 7.;
#[path = "../../../core/tests/shared/thin.rs"]
mod thin;

type Mass = MassProps3D;
type Force = Forces3D;
type ImpulseMap = ManifoldImpulses3D;
use crate::math::SoftCoeffs;
const DIMENSION: usize = 3;
#[path = "../../../core/tests/shared/loads.rs"]
mod loads;

#[path = "../../../core/tests/shared/resting_stacks.rs"]
mod resting_stacks;

fn column_load(w: &mut World, e: Entity, mass: f32, acceleration: f32) {
    w.insert_resource(Gravity3D {
        acceleration: [0., -acceleration, 0.],
    });
    set(
        w,
        e,
        Mass {
            inv_mass: 1. / mass,
            inv_inertia: [6. / mass, 6. / mass, 6. / mass, 0., 0., 0.],
            ..Default::default()
        },
    );
}

#[path = "../../../core/tests/shared/load_probe.rs"]
mod load_probe;
pub(crate) use load_probe::Condition;
pub(crate) use load_probe::{LoadProbe, SupportFault};

fn spin(w: &mut World, e: Entity, axis: usize, rate: f32) {
    let mut v = *w.require::<Velocity>(e);
    v.angular[axis] = rate;
    set(w, e, v);
}

fn terrain(w: &mut World, offset: f32) {
    let vertices =
        [(-8., -8.), (-8., 8.), (8., -8.), (8., 8.)].map(|(x, z)| Vec3::new(offset + x, 0., z));
    let mesh = TriMesh3D::seal(vertices.to_vec(), vec![[0, 1, 2], [2, 1, 3]]).unwrap();
    w.insert_resource(Shapes3D::seal(vec![], vec![mesh]).unwrap());
    let e = body(w, 0., 0., MotionKind::STATIC, circle(1.));
    w.insert(
        e,
        ShapeRef {
            table_kind: 2,
            ordinal: 0,
        },
    );
}

#[path = "../../../core/tests/shared/plate_drops.rs"]
mod plate_drops;

fn arm(w: &mut World, fault: SupportFault) {
    w.capability_mut::<Tier>().state.2.ccd.fault = fault;
}

#[path = "../common/top_load.rs"]
mod top_load;

#[test]
#[ignore = "hourly: supported clamps preserve quiet time"]
fn resetting_quiet_time_at_a_supported_clamp_is_refused() {
    assert_eq!(
        top_load::swept_top_load(|w| arm(w, SupportFault::ResetOnClamp)),
        Err("supported clamp reset quiet time")
    );
}

#[path = "../../../core/tests/shared/impact_kinds.rs"]
mod impact_kinds;

type Joint = Joint3D;
#[path = "../../../core/tests/shared/capacity.rs"]
mod capacity;

#[path = "../../../core/tests/shared/tick_reads.rs"]
mod tick_reads;

fn rolling_velocity(speed: f32, radius: f32) -> Velocity3D {
    Velocity3D {
        linear: [speed, 0., 0.],
        angular: [0., 0., -speed / radius],
        ..Default::default()
    }
}
/// The largest amount by which a rolling row's spent angular impulse exceeds
/// its arm times the normal impulse it holds, and how many rows roll.
fn rolled_beyond_load(sim: &mut Sim) -> (f32, usize) {
    sim.edit(|w| {
        let scratch = &w.capability::<Tier>().state.2;
        scratch
            .rows
            .iter()
            .zip(&scratch.rolls)
            .filter(|(_, roll)| roll.arm > 0.)
            .fold((0f32, 0), |(worst, n), (r, roll)| {
                let load: f32 = r.j[..r.count].iter().sum::<f32>();
                (
                    worst.max(exact_game_math::sqrt(roll.spent.dot(roll.spent)) - roll.arm * load),
                    n + 1,
                )
            })
    })
}
#[path = "../../../core/tests/shared/rolling.rs"]
mod rolling;

/// The most spin a box spinning about the normal of a floor reaches, both in
/// an admitted rotation a little longer than one, with and without rolling
/// resistance.
fn spin_about_a_long_normal(arm: Option<f32>) -> f32 {
    let mut sim = rolling::rolling_scene();
    let ball = sim.edit(|w| {
        gravity(w);
        let f = floor(w);
        let mut pose = w.require::<Transform>(f).0;
        pose.rotation = Quat {
            x: 0.,
            y: 0.,
            z: 1.000_04,
            w: 0.,
        };
        w.insert(f, Transform(pose));
        let slick = Material {
            friction: 0.,
            restitution: 0.,
        };
        w.insert(f, slick);
        let ball = body(w, 0., 0.5, MotionKind::DYNAMIC, block(0.5, 0.5));
        w.insert(
            ball,
            Transform(Pose {
                translation: Vec3::new(0., 0.5, 0.),
                rotation: pose.rotation,
                ..Pose::IDENTITY
            }),
        );
        rolling_mass(w, ball, 0.5);
        w.insert(ball, slick);
        set(
            w,
            ball,
            Velocity3D {
                angular: [0., 5., 0.],
                ..Default::default()
            },
        );
        if let Some(arm) = arm {
            w.insert(ball, RollingResistance { arm });
        }
        ball
    });
    let mut most = 0f32;
    for _ in 0..30 {
        sim.step(1);
        let v = sim.world().require::<Velocity3D>(ball);
        most = most.max(v.angular.iter().map(|x| x * x).sum::<f32>().sqrt());
    }
    most
}

/// Spin about the contact normal is not rolling: rolling resistance adds no
/// spin to it, even where the normal is a little longer than one.
#[test]
fn rolling_resistance_adds_no_spin_about_a_long_face_normal() {
    let free = spin_about_a_long_normal(None);
    let resisted = spin_about_a_long_normal(Some(0.05));
    println!("spin about a long normal: at most {resisted} resisted, {free} free");
    assert!(
        resisted <= free * (1. + 1e-6),
        "spin grew to {resisted} from {free}"
    );
}
