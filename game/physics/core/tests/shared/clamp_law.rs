//! Mass-weighted projection onto the intersection of the measured contact half-spaces.
use super::*;

const DIM: usize = 24;
type Row = [f64; DIM];
fn dot(a: Row, b: Row) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

// Enumerate binding subsets. A one-plane Gram system is a scalar division;
// two planes use their 2x2 determinant. Pivot the larger systems.
pub(super) fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    if b.len() == 1 {
        return (a[0][0] > 0.).then(|| vec![b[0] / a[0][0]]);
    }
    if b.len() == 2 {
        let det = a[0][0] * a[1][1] - a[1][0] * a[0][1];
        return (det > 1e-14).then(|| {
            vec![
                (b[0] * a[1][1] - b[1] * a[0][1]) / det,
                (b[1] * a[0][0] - b[0] * a[1][0]) / det,
            ]
        });
    }
    for i in 0..b.len() {
        let p = (i..b.len()).max_by(|&x, &y| a[x][i].abs().total_cmp(&a[y][i].abs()))?;
        if a[p][i].abs() < 1e-14 {
            return None;
        }
        a.swap(i, p);
        b.swap(i, p);
        let diag = a[i][i];
        for x in &mut a[i] {
            *x /= diag;
        }
        b[i] /= diag;
        for j in 0..b.len() {
            if i == j {
                continue;
            }
            let k = a[j][i];
            for c in i..b.len() {
                a[j][c] -= k * a[i][c];
            }
            b[j] -= k * b[i];
        }
    }
    Some(b)
}
// A Gram determinant squares the angle between almost opposite planes.
// If it loses their rank, eliminate the binding equations on the velocity
// components themselves. Minimize the remaining unconstrained quadratic.
fn primal(v: Row, inv: Row, rows: &[&(Row, f64)]) -> Option<(Row, Vec<f64>)> {
    let m = rows.len();
    let mut ids: Vec<_> = (0..DIM)
        .filter(|&i| inv[i] > 0. && rows.iter().any(|(n, _)| n[i] != 0.))
        .collect();
    if m > ids.len() {
        return None;
    }
    let mut equations: Vec<Vec<_>> = rows
        .iter()
        .enumerate()
        .map(|(j, (n, b))| {
            let fixed = (0..DIM)
                .filter(|&i| inv[i] == 0.)
                .map(|i| n[i] * v[i])
                .sum::<f64>();
            ids.iter()
                .map(|&i| n[i] * inv[i].sqrt())
                .chain([b - fixed])
                .chain((0..m).map(|k| f64::from(k == j)))
                .collect()
        })
        .collect();
    let dim = ids.len();
    for k in 0..m {
        let (i, j) = (k..m)
            .flat_map(|i| (k..dim).map(move |j| (i, j)))
            .max_by(|&(i, j), &(a, b)| equations[i][j].abs().total_cmp(&equations[a][b].abs()))?;
        let q = equations[i][j];
        if q.abs() < 1e-15 {
            return None;
        }
        ids.swap(k, j);
        equations.swap(i, k);
        for r in &mut equations {
            r.swap(k, j);
        }
        for x in &mut equations[k] {
            *x /= q;
        }
        let pivot = equations[k].clone();
        for (i, r) in equations.iter_mut().enumerate() {
            if i != k {
                let factor = r[k];
                for (x, p) in r.iter_mut().zip(&pivot) {
                    *x -= factor * p;
                }
            }
        }
    }
    let initial: Vec<_> = ids.iter().map(|&i| v[i] / inv[i].sqrt()).collect();
    let gram = (m..dim)
        .map(|i| {
            (m..dim)
                .map(|j| f64::from(i == j) + equations.iter().map(|r| r[i] * r[j]).sum::<f64>())
                .collect()
        })
        .collect();
    let rhs = (m..dim)
        .map(|j| {
            initial[j]
                + equations
                    .iter()
                    .zip(&initial)
                    .map(|(r, u)| r[j] * (r[dim] - u))
                    .sum::<f64>()
        })
        .collect();
    let free = solve(gram, rhs)?;
    let mut point: Vec<_> = equations
        .iter()
        .map(|r| r[dim] - r[m..dim].iter().zip(&free).map(|(a, b)| a * b).sum::<f64>())
        .collect();
    point.extend(free);
    let mut candidate = v;
    for (&i, &x) in ids.iter().zip(&point) {
        candidate[i] = x * inv[i].sqrt();
    }
    let lambda = (0..m)
        .map(|j| {
            (0..m)
                .map(|k| equations[k][dim + 1 + j] * (initial[k] - point[k]))
                .sum()
        })
        .collect();
    Some((candidate, lambda))
}

fn dual(v: Row, inv: Row, active: &[&(Row, f64)]) -> Option<(Row, Vec<f64>)> {
    let columns: Vec<Row> = active
        .iter()
        .map(|(n, _)| std::array::from_fn(|k| inv[k] * n[k]))
        .collect();
    let gram = active
        .iter()
        .map(|(n, _)| columns.iter().map(|c| dot(*c, *n)).collect())
        .collect();
    let Some(lambda) = solve(gram, active.iter().map(|(n, b)| dot(v, *n) - b).collect()) else {
        return None;
    };

    let candidate = std::array::from_fn(|k| {
        v[k] - columns
            .iter()
            .zip(&lambda)
            .map(|(c, l)| c[k] * l)
            .sum::<f64>()
    });
    Some((candidate, lambda))
}

fn oracle(v: Row, inv: Row, planes: &[(Row, f64)]) -> Row {
    for method in [dual, primal] {
        for mask in 0..1usize << planes.len() {
            let active: Vec<_> = planes
                .iter()
                .enumerate()
                .filter(|(j, _)| mask & (1 << j) != 0)
                .map(|(_, r)| r)
                .collect();
            let Some((candidate, lambda)) = method(v, inv, &active) else {
                continue;
            };
            if lambda.iter().any(|&x| x < -1e-9) {
                continue;
            }
            if planes.iter().all(|(n, b)| {
                let sum = (0..DIM)
                    .map(|k| n[k].abs() * v[k].abs().max(candidate[k].abs()))
                    .sum::<f64>();
                dot(candidate, *n) <= b + 32. * f64::EPSILON * (1. + sum) + 1e-9
            }) {
                return candidate;
            }
        }
    }
    panic!("inconsistent contact planes {planes:?}, input {v:?}, inverse {inv:?}");
}

pub(super) fn setup(w: &mut World) {
    no_gravity(w);
    w.resource_mut::<Limits>().max_ccd_advances = 0;
    let mut c = w.resource_mut::<PhysicsConfig>();
    c.substeps = 1;
    c.contact_hertz = 12.;
    drop(c);
    w.capability_mut::<Tier>().state.2.ccd.audit.law = Some(vec![]);
}

pub(super) fn samples(sim: &mut Sim) -> Vec<(crate::V, [crate::Body; 2], [crate::Body; 2])> {
    sim.edit(|w| {
        w.capability::<Tier>()
            .state
            .2
            .ccd
            .audit
            .law
            .as_ref()
            .unwrap()
            .iter()
            .map(|(n, ids, input, output, ..)| (*n, ids.map(|i| input[i]), ids.map(|i| output[i])))
            .collect()
    })
}
pub(super) fn measure(sim: &mut Sim) -> (usize, f64, f64, f64) {
    let samples = sim.edit(|w| {
        w.capability::<Tier>()
            .state
            .2
            .ccd
            .audit
            .law
            .clone()
            .unwrap()
    });
    let mut planes: Vec<(Row, f64)> = vec![];
    let mut readings = (0, 0f64, 0f64, 0f64);
    let mut substep = None;
    for (normal, ids, input, output, sub, attachments) in samples {
        if substep.replace(sub) != Some(sub) {
            planes.clear();
        }
        assert!(input.len() * 3 <= DIM);
        let n = vector(normal);
        let inv: Row = std::array::from_fn(|k| {
            input
                .get(k / 3)
                .filter(|b| b.dynamic())
                .map_or(0., |b| f64::from(b.mass.inv_mass))
        });
        let v = std::array::from_fn(|k| input.get(k / 3).map_or(0., |b| vector(b.v)[k % 3]));
        let actual = std::array::from_fn(|k| output.get(k / 3).map_or(0., |b| vector(b.v)[k % 3]));
        let row = std::array::from_fn(|k| {
            if k / 3 == ids[0] {
                n[k % 3]
            } else if k / 3 == ids[1] {
                -n[k % 3]
            } else {
                0.
            }
        });
        if !attachments.is_empty() {
            for (i, speed) in attachments {
                let expected = vector(speed);
                let tolerance = 3e-5 * (1. + dot(v, v).sqrt());
                for k in 0..3 {
                    readings.2 = readings
                        .2
                        .max((actual[3 * i + k] - expected[k]).abs() / tolerance);
                }
            }
            readings.0 += 1;
            continue;
        }
        if !planes.contains(&(row, 0.)) {
            planes.push((row, 0.));
        }
        for i in ids {
            if input[i].dynamic() {
                readings.3 = readings.3.max(
                    planes
                        .iter()
                        .filter(|(row, _)| row[i * 3..i * 3 + 3].iter().any(|&v| v != 0.))
                        .count() as f64,
                );
            }
        }
        // A carried or fixed root supplies a rate on a boundary of this
        // component. It cannot transmit impulses into a separate component.
        let mut mobile = vec![false; input.len()];
        for i in ids {
            mobile[i] = input[i].dynamic();
        }
        let adjacent = |p: &Row, i: usize| p[3 * i..3 * i + 3].iter().any(|&v| v != 0.);
        loop {
            let mut changed = false;
            for (p, _) in &planes {
                if mobile
                    .iter()
                    .enumerate()
                    .any(|(i, on)| *on && adjacent(p, i))
                {
                    for (i, on) in mobile.iter_mut().enumerate() {
                        if !*on && input[i].dynamic() && adjacent(p, i) {
                            *on = true;
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let component: Vec<_> = planes
            .iter()
            .copied()
            .filter(|(p, _)| {
                mobile
                    .iter()
                    .enumerate()
                    .any(|(i, on)| *on && adjacent(p, i))
            })
            .collect();
        let want = oracle(v, inv, &component);
        let energy = |v: Row| {
            (0..DIM)
                .filter(|&k| inv[k] > 0.)
                .map(|k| 0.5 * v[k] * v[k] / inv[k])
                .sum::<f64>()
        };
        let tolerance = 3e-5 * (1. + energy(v) + energy(want));
        // Equality tests both the mass-weighted normal impulse and all unconstrained tangents.
        readings.0 += 1;
        readings.1 = readings.1.max((energy(actual) - energy(want)) / tolerance);
        readings.2 = readings.2.max(
            (0..DIM)
                .map(|k| (actual[k] - want[k]).abs())
                .fold(0., f64::max)
                / (3e-5 * (1. + dot(v, v).sqrt())),
        );
        // Zero is feasible for all static supports and for an isolated
        // dynamic pair. The mass projection then cannot increase energy.
        if planes.iter().all(|(_, speed)| *speed >= 0.)
            && input.iter().all(|b| b.dynamic() || b.v == crate::V::ZERO)
        {
            assert!(energy(actual) <= energy(v) + tolerance);
        }
    }
    readings
}

fn balls(cos: f32, partner: Option<f32>, third: bool) -> Sim {
    balls_at(cos, partner, third, 0., 0.)
}
fn balls_at(cos: f32, partner: Option<f32>, third: bool, gap: f32, shift: f32) -> Sim {
    balls_with_mass(cos, partner, third, gap, shift, 1.)
}
fn balls_with_mass(
    cos: f32,
    partner: Option<f32>,
    third: bool,
    gap: f32,
    shift: f32,
    inverse: f32,
) -> Sim {
    let mut sim = scene();
    sim.edit(|w| {
        setup(w);
        let sin = if cos == 0.9 {
            0.436
        } else {
            (1. - cos * cos).sqrt()
        };
        let k = body(w, 0., 0., 2, circle(0.125));
        let m = body(
            w,
            (0.25 + gap)
                * if partner.is_some_and(|p| p > 2.) {
                    -1.
                } else {
                    1.
                },
            0.,
            if partner.is_some() { 2 } else { 0 },
            circle(0.125),
        );
        let mut mass = *w.require::<Mass>(m);
        mass.inv_mass = inverse;
        set(w, m, mass);
        let b = body(w, shift + 0.136 * cos, -0.136 * sin, 0, circle(0.01));
        if third && !PLANAR {
            let mut p = w.require::<Transform>(b).0;
            p.translation.y *= -0.6;
            p.translation.z = 0.8 * 0.136 * sin;
            w.insert(b, Transform(p));
        }
        for e in [k, m, b] {
            w.insert(
                e,
                Material {
                    friction: 0.,
                    restitution: 0.,
                },
            );
        }
        if third {
            let c = body(w, 0.002, 0.138, 0, circle(0.01));
            w.insert(
                c,
                Material {
                    friction: 0.,
                    restitution: 0.,
                },
            );
        }
        select_sweep(w, k, true);
        select_sweep(w, m, true);
        motion(
            w,
            k,
            Vec3::new(
                2.,
                if third { 1. } else { 0. },
                if third && !PLANAR { 1. } else { 0. },
            ),
            Vec3::ZERO,
        );
        motion(w, m, Vec3::X * partner.unwrap_or(0.), Vec3::ZERO);
    });
    sim.step(1);
    sim
}
#[test]
fn clamp_law_three_balls() {
    let mut touching = balls(0.9, Some(1.), false);
    let first = measure(&mut touching);
    let mut kinetic = 0.;
    touching.world().query::<&Velocity>().for_each(|v| {
        kinetic += v
            .linear
            .into_iter()
            .map(|x| f64::from(x).powi(2))
            .sum::<f64>()
            / 2.;
    });
    println!(
        "three balls starting in contact: {} clamps, final energy {kinetic}",
        first.0
    );
    assert!(first.0 > 0 && first.1 <= 1. && first.2 <= 1.);
    let mut sim = balls_at(0.9, Some(1.), false, 0.006, 0.012);
    let r = measure(&mut sim);
    let total = sim.edit(|w| {
        let events = w
            .capability::<Tier>()
            .state
            .2
            .ccd
            .audit
            .law
            .as_ref()
            .unwrap();
        events
            .last()
            .unwrap()
            .3
            .iter()
            .filter(|b| b.dynamic())
            .map(|b| {
                vector(b.v).into_iter().map(|v| v * v).sum::<f64>()
                    / (2. * f64::from(b.mass.inv_mass))
            })
            .sum::<f64>()
    });
    println!(
        "three balls with flight gaps: {} clamps, final clamp energy {total}",
        r.0
    );
    assert!(
        r.3 >= 2. && r.1 <= 1. && r.2 <= 1.,
        "{r:?}, total kinetic energy {total}"
    );
}
#[test]
fn clamp_law_planes() {
    let mut max = [0f64; 3];
    for degree in 0..=180 {
        let cos = exact_game_math::cos((degree as f32).to_radians());
        for partner in [None, Some(0.), Some(1.)] {
            for third in [false, true] {
                let r = measure(&mut balls(cos, partner, third));
                max = [max[0].max(r.1), max[1].max(r.2), max[2].max(r.3)];
            }
        }
    }
    assert!(max[2] >= 2. && max[0] <= 1. && max[1] <= 1., "{max:?}");
}

/// A translating prescribed wall supplies its own normal rate. Attachment
/// holds the translating frame for the remainder of this substep.
#[test]
fn clamp_law_prescribed_rates() {
    for slope in [-0.8f32, -0.3, 0., 0.6] {
        let q = exact_game_math::Quat::from_axis_angle(Vec3::Z, slope);
        let n = q.rotate(Vec3::Y);
        let tangent = q.rotate(Vec3::X);
        for rate in [-1., 0., 1.5] {
            let mut sim = scene();
            let ball = sim.edit(|w| {
                setup(w);
                let centre = n * (-0.25);
                let wall = body(w, centre.x, centre.y, 1, block(3., 0.25));
                let pose = Pose {
                    translation: centre,
                    rotation: q,
                    ..Pose::IDENTITY
                };
                w.insert(wall, Transform(pose));
                let target = Pose {
                    translation: centre + (n * rate + tangent * 2.) / 60.,
                    ..pose
                };
                w.insert(
                    wall,
                    KinematicTarget {
                        active: 1,
                        pose: target,
                    },
                );
                let start = n * 0.131;
                let ball = body(w, start.x, start.y, 2, circle(0.125));
                for e in [wall, ball] {
                    w.insert(
                        e,
                        Material {
                            friction: 0.,
                            restitution: 0.,
                        },
                    );
                }
                select_sweep(w, ball, true);
                motion(w, ball, n * (rate - 3.) + tangent * 0.4, Vec3::ZERO);
                ball
            });
            sim.step(1);
            let (count, energy, change, _) = measure(&mut sim);
            assert!(
                count > 0 && energy <= 1. && change <= 1.,
                "normal {n:?}, rate {rate}: energy {energy}, change {change}"
            );
            let want = n * rate + tangent * 2.;
            let got = sim.world().require::<Velocity>(ball).linear;
            assert!(
                (got[0] - want.x).abs().max((got[1] - want.y).abs()) < 3e-5,
                "normal {n:?} rate {rate}: {got:?} expected {want:?}"
            );
        }
    }
}

#[test]
fn clamp_law_coupled_moving_partner() {
    let mut count = 0;
    for degree in [1, 3, 8, 15, 30] {
        for (speed, inverse) in [(3., 0.125), (4., 1.), (5., 4.)] {
            let cos = exact_game_math::cos((degree as f32).to_radians());
            let r = measure(&mut balls_with_mass(
                cos,
                Some(speed),
                false,
                0.006,
                0.02,
                inverse,
            ));
            assert!(
                r.1 <= 1. && r.2 <= 1.,
                "angle {degree} speed {speed}: {r:?}"
            );
            count += usize::from(r.3 >= 2.);
        }
    }
    assert!(count > 0);
}

/// The first wall removes the downward velocity. Scale its surviving tangent
/// so that it still reaches the second wall, even one degree from parallel.
#[test]
fn clamp_law_meets_both_walls_at_every_interior_degree() {
    use exact_game_math::Quat;
    for degree in 1..180 {
        let theta = (degree as f32).to_radians();
        let (sin, cos) = exact_game_math::sin_cos(theta);
        let normal = Vec3::new(sin, -cos, 0.);
        let rotation = Quat::from_axis_angle(Vec3::Z, theta - std::f32::consts::FRAC_PI_2);
        let mut sim = scene();
        sim.edit(|w| {
            setup(w);
            let ball = body(w, 0., 0.131, 2, circle(0.125));
            let floor = floor(w);
            let centre = normal * (normal.y * 0.131 + 0.125 + 0.05 + 0.03);
            let other = body(w, centre.x, centre.y, 0, block(0.05, 12.));
            w.insert(
                other,
                Transform(Pose {
                    translation: centre,
                    rotation,
                    ..Pose::IDENTITY
                }),
            );
            for e in [ball, floor, other] {
                w.insert(
                    e,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
            }
            select_sweep(w, ball, true);
            motion(w, ball, Vec3::new(4. / sin, -6., 0.), Vec3::ZERO);
        });
        sim.step(1);
        let (count, energy, change, planes) = measure(&mut sim);
        assert!(
            count >= 2 && planes >= 2. && energy <= 1. && change <= 1.,
            "angle {degree}: {count} clamps, {planes} planes, energy {energy}, velocity {change}"
        );
    }
}

#[test]
fn clamp_law_oracle_refuses_a_lost_crease_velocity() {
    let mut sim = balls_at(0.9, Some(1.), false, 0.006, 0.012);
    let passing = measure(&mut sim);
    assert!(passing.3 >= 2. && passing.1 <= 1. && passing.2 <= 1.);
    sim.edit(|w| {
        let audit = &mut w.capability_mut::<Tier>().state.2.ccd.audit;
        let (_, ids, before, after, ..) = audit.law.as_mut().unwrap().last_mut().unwrap();
        // Seed the former stall at a second plane by losing its tangent.
        for i in *ids {
            if before[i].dynamic() {
                after[i].v = crate::V::ZERO;
            }
        }
    });
    assert!(measure(&mut sim).2 > 1.);
}

#[test]
fn clamp_law_discards_an_abandoned_attempt() {
    let mut sim = balls_at(0.9, Some(1.), false, 0.006, 0.012);
    sim.edit(|w| {
        let audit = &mut w.capability_mut::<Tier>().state.2.ccd.audit;
        let old = audit.law.as_mut().unwrap().last_mut().unwrap();
        old.4 = u64::MAX;
    });
    sim.step(1);
    sim.edit(|w| {
        let cap = w.capability::<Tier>();
        let audit = &cap.state.2.ccd.audit;
        let samples = audit.law.as_ref().unwrap();
        assert!(samples.iter().all(|s| s.4 != u64::MAX));
        assert_eq!(samples.len(), audit.clamps.len());
    });
}

#[test]
fn sweep_domain_accepts_each_boundary_and_refuses_the_next_placement() {
    use exact_game_physics_core::{
        StepError, SweepBound, SWEEP_MAX_COORDINATE, SWEEP_MAX_RATE, SWEEP_MAX_SUPPORT_COORDINATE,
        SWEEP_MIN_RADIUS,
    };
    for (field, limit) in [
        (SweepBound::Rate, SWEEP_MAX_RATE),
        (SweepBound::Coordinate, SWEEP_MAX_COORDINATE),
        (SweepBound::SupportCoordinate, SWEEP_MAX_SUPPORT_COORDINATE),
        (SweepBound::SolidRadius, SWEEP_MIN_RADIUS),
    ] {
        for beyond in [false, true] {
            let delta = u32::from(beyond);
            let value = f32::from_bits(if field == SweepBound::SolidRadius {
                limit.to_bits() - delta
            } else {
                limit.to_bits() + delta
            });
            for sign in [-1., 1.] {
                let mut sim = scene();
                let root = sim.edit(|w| {
                    setup(w);
                    w.resource_mut::<PhysicsConfig>().dt = 1. / SWEEP_MAX_RATE;
                    let at = if field == SweepBound::Coordinate {
                        sign * value
                    } else {
                        0.
                    };
                    let r = if field == SweepBound::SolidRadius {
                        value
                    } else {
                        0.125
                    };
                    let e = body(w, at, 0., 2, circle(r));
                    if field == SweepBound::SupportCoordinate {
                        mass_centre(w, e, Vec3::X * (sign * value));
                    }
                    select_sweep(w, e, true);
                    if field == SweepBound::Rate {
                        motion(w, e, Vec3::X * (sign * value), Vec3::ZERO);
                    }
                    e
                });
                let before = sim.save();
                let mut loaded = Sim::load::<Scene>(&before).unwrap();
                let result = sim.edit(step);
                assert_eq!(loaded.edit(step).err(), result.as_ref().err().copied());
                assert_eq!(loaded.save(), sim.save());
                if beyond {
                    assert_eq!(
                        result.err(),
                        Some(StepError::SweepDomain {
                            body: EntityKey::from_entity(root),
                            bound: field,
                            value_bits: f64::from(value).to_bits()
                        })
                    );
                    assert_eq!(sim.save(), before);
                } else {
                    assert!(result.is_ok(), "{field:?} {sign}: {result:?}");
                }
            }
        }
    }
}
