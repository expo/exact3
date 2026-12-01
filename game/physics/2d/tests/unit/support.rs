//! Energy and position over ten seconds of swept support.
#[path = "../common/mod.rs"]
mod common;
use common::*;
use exact_game_math::Quat;
type Tier = Physics2D;
type Rigid = RigidBody2D;

fn gravity(w: &mut World) {
    w.insert_resource(Gravity2D {
        acceleration: [0., -10.],
    });
}

fn kinetic(w: exact_game_core::Read<'_>, e: Entity) -> f32 {
    let v = w.require::<Velocity2D>(e);
    0.5 * (v.linear.iter().map(|x| x * x).sum::<f32>() + (v.angular * v.angular) / 6.)
}

#[path = "../../../core/tests/shared/energy.rs"]
mod energy;

type Velocity = Velocity2D;
fn speeds(v: &Velocity) -> (f32, f32) {
    (
        v.linear.iter().map(|x| x * x).sum::<f32>().sqrt(),
        v.angular.abs(),
    )
}
fn rolling_spin(v: &Velocity) -> f32 {
    v.angular
}

fn rolling_mass(w: &mut World, e: Entity, radius: f32) {
    let inertia = 2. / (radius * radius);
    set(
        w,
        e,
        MassProps2D {
            inv_mass: 1.,
            inv_inertia: inertia,
            ..Default::default()
        },
    );
}
const ROLL_FACTOR: f32 = 2. / 3.;
#[path = "../../../core/tests/shared/thin.rs"]
mod thin;

type Mass = MassProps2D;
type Force = Forces2D;
type ImpulseMap = ManifoldImpulses2D;
use crate::math::SoftCoeffs;
const DIMENSION: usize = 2;
#[path = "../../../core/tests/shared/loads.rs"]
mod loads;

#[path = "../../../core/tests/shared/resting_stacks.rs"]
mod resting_stacks;

fn column_load(w: &mut World, e: Entity, mass: f32, acceleration: f32) {
    w.insert_resource(Gravity2D {
        acceleration: [0., -acceleration],
    });
    set(
        w,
        e,
        Mass {
            inv_mass: 1. / mass,
            inv_inertia: 6. / mass,
            ..Default::default()
        },
    );
}

#[path = "../../../core/tests/shared/load_probe.rs"]
mod load_probe;
pub(crate) use load_probe::Condition;
pub(crate) use load_probe::{LoadProbe, SupportFault};

fn spin(w: &mut World, e: Entity, axis: usize, rate: f32) {
    assert_eq!(axis, 2);
    let mut v = *w.require::<Velocity>(e);
    v.angular = rate;
    set(w, e, v);
}

fn terrain(w: &mut World, offset: f32) {
    let vertices = [-10., -8., 8., 10.].map(|x| exact_game_math::Vec2::new(offset + x, 0.));
    w.insert_resource(Shapes2D::seal(vec![], vec![vertices.to_vec()]).unwrap());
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

#[test]
#[ignore = "hourly: box support on chain terrain"]
fn ordinary_box_on_a_chain() {
    for (x, y, vx, vy, swept) in [
        (0., 0.5, 0., 0., true),
        (0., 0.5, 2., 0., true),
        (0., 1.1, 0., -30., true),
        (10000., 0.501, 0., 0., false),
    ] {
        let mut sim = scene();
        let e = sim.edit(|w| {
            gravity(w);
            terrain(w, x);
            let e = body(w, x, y, MotionKind::DYNAMIC, block(0.5, 0.5));
            velocity(w, e, vx, vy);
            select_sweep(w, e, swept);
            e
        });
        sim.step(240);
        let p = sim.world().require::<Transform>(e).0.translation;
        let v = sim.world().require::<Velocity>(e);
        println!(
            "chain {x} {y} {vx} {vy} {swept} travel {} gap {} sleep {}",
            p.x - x,
            p.y - 0.5,
            v.flags
        );
        assert_eq!(v.flags, FLAG_ASLEEP);
        if vx > 0. {
            let mut solid = scene();
            let other = solid.edit(|w| {
                gravity(w);
                body(w, 0., -0.5, MotionKind::STATIC, block(10., 0.5));
                let e = body(w, x, y, MotionKind::DYNAMIC, block(0.5, 0.5));
                velocity(w, e, vx, vy);
                select_sweep(w, e, swept);
                e
            });
            solid.step(240);
            let reference = solid.world().require::<Transform>(other).0.translation.x;
            assert!((reference - p.x).abs() < 0.000141);
        } else if vy < 0. {
            assert!((p.x - x + 1.424495e-6).abs() < 1e-8);
        } else {
            assert_eq!(p.x, x);
        }
        assert!((p.y - 0.5).abs() < 1e-4);
    }
}

fn arm(w: &mut World, fault: SupportFault) {
    w.capability_mut::<Tier>().state.2.ccd.fault = fault;
}

#[path = "../../../core/tests/shared/impact_kinds.rs"]
mod impact_kinds;

type Joint = Joint2D;
#[path = "../../../core/tests/shared/capacity.rs"]
mod capacity;

#[path = "../../../core/tests/shared/tick_reads.rs"]
mod tick_reads;

fn rolling_velocity(speed: f32, radius: f32) -> Velocity2D {
    Velocity2D {
        linear: [speed, 0.],
        angular: -speed / radius,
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
                let load: f32 = r.j.x + r.j.y;
                (worst.max(roll.spent.abs() - roll.arm * load), n + 1)
            })
    })
}
#[path = "../../../core/tests/shared/rolling.rs"]
mod rolling;

/// The least scratch limit at which the first step of `sim` with three balls
/// resting on a floor is admitted, and the rows that step gathers.
fn least_scratch(sim: fn() -> Sim) -> (u32, usize) {
    let build = |limit| {
        let mut s = sim();
        s.edit(|w| {
            gravity(w);
            floor(w);
            for x in [-2., 0., 2.] {
                body(w, x, 0.5, MotionKind::DYNAMIC, circle(0.5));
            }
            w.resource_mut::<Limits>().max_scratch_bytes = limit;
        });
        s
    };
    let (mut low, mut high) = (0u32, 64 << 20);
    while high - low > 1 {
        let mid = low + (high - low) / 2;
        match build(mid).edit(|w| step(w).is_ok()) {
            true => high = mid,
            false => low = mid,
        }
    }
    let mut s = build(high);
    s.edit(|w| step(w).unwrap());
    let rows = s.edit(|w| w.capability::<Tier>().state.2.rows.len());
    (high, rows)
}

/// A world that registers rolling resistance charges its solve order, one
/// index of eight bytes per gathered row, to the scratch limit before the
/// solve: its least admitted limit is that much above the same world's
/// without the column, and one byte less is refused.
#[test]
fn the_rolling_solve_order_is_charged_to_scratch_at_its_boundary() {
    let (plain, rows) = least_scratch(scene);
    let (rolling, rolled) = least_scratch(rolling::rolling_scene);
    println!("least scratch {plain} without rolling, {rolling} with, {rows} rows");
    assert!(rows >= 3 && rows == rolled, "{rows} and {rolled} rows");
    assert_eq!(u64::from(rolling - plain), 8 * rows as u64);
}
