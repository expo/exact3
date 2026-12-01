//! One D2 normal update of two points on a face, against the scalar and packed rows.
use super::*;
use exact_game_math::Vec3;

#[derive(Clone, Copy, Default)]
struct End {
    position: Vec3,
    linear: Vec3,
    spin: Vec3,
    inverse_mass: f32,
    inertia: [f32; 6],
}

#[derive(Clone, Copy)]
struct Face {
    ends: [End; 2],
    normal: Vec3,
    arm: [Vec3; 2],
    separation: [f32; 2],
    old: [f32; 2],
    swept: bool,
}

const SOFT: SoftCoeffs = SoftCoeffs {
    mass_scale: 0.77,
    impulse_scale: 0.23,
    bias_rate: 32.,
};
const H: f32 = 1. / 240.;
const DEPTH: f32 = 0.005;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Case {
    Interior,
    First,
    Second,
    Zero,
    NeitherBoundary,
    Sequential,
    FirstOnly,
    SecondOnly,
    Disabled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Order {
    Specified,
    HighDiagonalFirst,
    HighCouplingFirst,
    DiagonalMassLast,
    CouplingMassLast,
    FirstArmResponse,
    LowSpeedFirst,
    SpeedDotZFirst,
    DiagonalDotZFirst,
    CouplingDotZFirst,
    UnitNormalMass,
    ResponseDotZFirst,
    NormalDotZFirst,
    IgnoreDiagonalSign,
    RawGapEnables,
    RawGapCoefficients,
    DistributeBias,
    CapEntireBias,
    LiftDuringImpact,
    OmitCoupledLoad,
    DecayFirst,
    GroupDeductions,
    SingleAddFirst,
    SingleDecayFirst,
    ProductBeforeCutoff,
    DivideInteriorTermsFirst,
    BoundaryBeforeInterior,
    SecondBeforeFirst,
    SecondBoundaryRule,
    ReverseSequential,
    StaleFirst,
    UnclampedFirst,
}
use Order::*;

fn dot(a: Vec3, b: Vec3, z_first: bool) -> f32 {
    let (x, y, z) = (a.x * b.x, a.y * b.y, a.z * b.z);
    if z_first {
        (z + y) + x
    } else {
        (x + y) + z
    }
}

impl Face {
    fn draw(random: &mut Mix, group: usize, lane: usize) -> Self {
        if group <= 1 {
            // K = 2I gives the cancellation. Scaling it overflows the two
            // interior numerators and determinant and separates the boundary rules.
            let scale = if group == 0 { 1. } else { 2f32.powi(65) };
            let speed = if group == 0 {
                f32::from_bits(0x3e4ccccc)
            } else {
                0.
            };
            let high = End {
                linear: Vec3::Y * speed,
                inverse_mass: scale,
                inertia: [scale, scale, scale, 0., 0., 0.],
                ..End::default()
            };
            let mut face = Self {
                ends: [End::default(), high],
                normal: Vec3::Y,
                arm: [-Vec3::X, Vec3::X],
                separation: [0.; 2],
                old: [if group == 0 { 0.1 } else { 1. }; 2],
                swept: false,
            };
            if group == 0 && lane >= 2 {
                // At subnormal speeds both one-point residuals can pass, or
                // the first boundary and the interior can both pass.
                let (linear, spin) = if lane == 2 { (7, 1) } else { (8, 2) };
                face.ends[1].linear = Vec3::Y * -f32::from_bits(linear);
                face.ends[1].spin = Vec3::Z * -f32::from_bits(spin);
                face.arm = [Vec3::X * 0.25, Vec3::X * 0.5];
                face.old = [0.; 2];
            }
            return face;
        }
        if SPATIAL && group == 2 {
            // Two corners of the gathered rank-one box contact. Retain the
            // nonzero seed of the corner with a negative rounded diagonal.
            let x = 4096f32.next_up();
            let corner = Vec3::new(x, 3. * x, 0.5);
            let low = End {
                linear: Vec3::Z,
                inverse_mass: 1.,
                inertia: [1., 9., 0., 3., 0., 0.],
                ..End::default()
            };
            return Self {
                ends: [low, End::default()],
                normal: Vec3::Z,
                arm: [corner, corner + Vec3::X],
                separation: [0.; 2],
                old: [0.5, 0.25],
                swept: false,
            };
        }
        let vector =
            |r: &mut Mix| Vec3::new(r.next(), r.next(), if SPATIAL { r.next() } else { 0. });
        let ends = core::array::from_fn(|_| End {
            position: vector(random),
            linear: vector(random) * 3.,
            spin: if SPATIAL {
                vector(random) * 8.
            } else {
                Vec3::Z * (8. * random.next())
            },
            inverse_mass: 0.1 + random.next().abs(),
            inertia: if (group + lane) % 7 == 0 {
                [0.; 6]
            } else {
                // Strict diagonal dominance makes the spatial tensor positive definite.
                let i = random.next().abs();
                [2. * i, 3. * i, i, 0.3 * i, -0.2 * i, 0.1 * i]
            },
        });
        let mut separation = [random.next(), random.next()];
        let swept = (group + lane) % 3 == 0;
        if swept && group % 2 == 0 {
            separation[lane % 2] = DEPTH * 0.5;
        }
        Self {
            ends,
            normal: vector(random).normalize_or_zero(),
            arm: [vector(random), vector(random)],
            separation,
            old: [random.next().abs(), random.next().abs()],
            swept,
        }
    }

    fn row(self, bodies: &mut Vec<Body>) -> Row {
        let first = bodies.len();
        for e in self.ends {
            bodies.push(block_mover(
                e.position,
                e.linear,
                e.spin,
                e.inverse_mass,
                e.inertia,
            ));
        }
        let points = [0, 1].map(|i| (block_vector(self.arm[i]), self.separation[i]));
        let mut row = contact(
            bodies,
            [first, first + 1],
            block_vector(self.normal),
            &points,
            first / 2,
        );
        row.mu = 0.;
        row.swept = self.swept;
        row.coeff = Some(SOFT);
        seed_impulses(&mut row, self.old);
        row
    }

    fn arms(self, i: usize) -> [Vec3; 2] {
        let [low, high] = self.ends;
        [
            self.arm[i],
            ((low.position + self.arm[i]) + self.normal * self.separation[i]) - high.position,
        ]
    }

    // The stored anchors and centres are binary32. Reconstruct the separation
    // they describe, including the rounding at the high body's local anchor.
    fn gaps(self) -> ([f32; 2], [f32; 2]) {
        let delta = self.ends[1].position - self.ends[0].position;
        let raw = [0, 1].map(|i| {
            let [lo, hi] = self.arms(i);
            dot(delta + (hi - lo), self.normal, false)
        });
        let support = raw.map(|gap| {
            if self.swept && gap > 0. && gap <= DEPTH {
                0.
            } else {
                gap
            }
        });
        (raw, support)
    }

    fn speed(self, i: usize, order: Order) -> f32 {
        let [lo, hi] = self.ends;
        let [r, s] = self.arms(i);
        let n = self.normal;
        if SPATIAL {
            let (a, b) = (lo.spin.cross(r), hi.spin.cross(s));
            let relative = if order == LowSpeedFirst {
                ((hi.linear - lo.linear) - a) + b
            } else {
                (hi.linear + b) - (lo.linear + a)
            };
            dot(n, relative, order == SpeedDotZFirst)
        } else {
            let v = dot(hi.linear - lo.linear, n, false);
            let (a, b) = (r.cross(n).z * lo.spin.z, s.cross(n).z * hi.spin.z);
            if order == LowSpeedFirst {
                (v - a) + b
            } else {
                (v + b) - a
            }
        }
    }

    fn masses(self, order: Order) -> ([f32; 2], f32) {
        let n = self.normal;
        let arms = [0, 1].map(|i| self.arms(i).map(|r| r.cross(n)));
        let mass = self.ends[0].inverse_mass + self.ends[1].inverse_mass;
        let entry = |i: usize, j: usize| {
            let diagonal = i == j;
            let start = if diagonal && SPATIAL && order != UnitNormalMass {
                mass * dot(n, n, order == NormalDotZFirst)
            } else {
                mass
            };
            let (left, right) = if order == FirstArmResponse {
                (j, i)
            } else {
                (i, j)
            };
            let reverse_dot = matches!(
                (diagonal, order),
                (true, DiagonalDotZFirst) | (false, CouplingDotZFirst)
            );
            let [low, high] = [0, 1].map(|k| {
                let a = arms[right][k];
                let [xx, yy, zz, xy, xz, yz] = self.ends[k].inertia;
                let rows = [
                    Vec3::new(xx, xy, xz),
                    Vec3::new(xy, yy, yz),
                    Vec3::new(xz, yz, zz),
                ];
                let [x, y, z] = rows.map(|row| dot(row, a, order == ResponseDotZFirst));
                dot(arms[left][k], Vec3::new(x, y, z), reverse_dot)
            });
            match (diagonal, order) {
                (true, HighDiagonalFirst) | (false, HighCouplingFirst) => (start + high) + low,
                (true, DiagonalMassLast) | (false, CouplingMassLast) => (low + high) + start,
                _ => (start + low) + high,
            }
        };
        ([entry(0, 0), entry(1, 1)], entry(0, 1))
    }

    fn reference(self, relax: bool, order: Order) -> (Case, [f32; 2]) {
        let old = self.old;
        let (diagonal, cross) = self.masses(order);
        let (raw, support) = self.gaps();
        let gap = if order == RawGapEnables { raw } else { support };
        // A planar contact has a positive inverse mass and adds squared
        // arms times nonnegative scalar inertias, so its divisor cannot be zero.
        let enabled = [0, 1].map(|i| {
            (gap[i] <= 0. || !self.swept && !relax)
                && (!SPATIAL || diagonal[i] > 0. || order == IgnoreDiagonalSign)
        });
        let terms = |i: usize, held_speed: f32| {
            let vn = self.speed(i, order);
            let gap = if order == RawGapCoefficients {
                raw[i]
            } else {
                support[i]
            };
            let (m, d, b) = if relax {
                (1., 0., 0.)
            } else if gap > 0. {
                (1., 0., gap / H)
            } else {
                let separation = if SPATIAL { raw[i] } else { support[i] };
                let raw_bias = SOFT.bias_rate * (separation + DEPTH).min(0.);
                let mut bias = raw_bias;
                if raw_bias < -3. {
                    let held = match order {
                        CapEntireBias => 0.,
                        _ if vn.abs() > 1. && order != LiftDuringImpact => 0.,
                        OmitCoupledLoad => diagonal[i] * old[i],
                        _ => held_speed,
                    };
                    let balanced = (SOFT.impulse_scale * held) / SOFT.mass_scale;
                    let bound = -(3. + balanced);
                    bias = if self.swept && raw_bias < bound {
                        -3.
                    } else {
                        raw_bias.max(bound)
                    };
                }
                (SOFT.mass_scale, SOFT.impulse_scale, bias)
            };
            let push = if order == DistributeBias {
                m * vn + m * b
            } else {
                m * (vn + b)
            };
            (push, d)
        };
        if enabled == [false, false] {
            return (Case::Disabled, old);
        }
        if enabled[0] != enabled[1] {
            let i = usize::from(enabled[1]);
            let (push, decay) = terms(i, diagonal[i] * old[i]);
            let mut answer = old;
            let delta = -push / diagonal[i];
            answer[i] = if order == SingleAddFirst {
                ((old[i] + delta) - decay * old[i]).max(0.)
            } else if order == SingleDecayFirst {
                ((old[i] - decay * old[i]) + delta).max(0.)
            } else {
                (old[i] + (delta - decay * old[i])).max(0.)
            };
            return (
                if i == 0 {
                    Case::FirstOnly
                } else {
                    Case::SecondOnly
                },
                answer,
            );
        }
        let [x, y] = [0, 1].map(|i| {
            let seed = diagonal[i] * old[i] + cross * old[1 - i];
            let (push, decay) = terms(i, seed);
            match order {
                DecayFirst => (seed - decay * seed) - push,
                GroupDeductions => seed - (push + decay * seed),
                _ => (seed - push) - decay * seed,
            }
        });
        let [a, b] = diagonal;
        let det = a * b - cross * cross;
        let cutoff = if order == ProductBeforeCutoff {
            1e-6 * (a * b)
        } else {
            (1e-6 * a) * b
        };
        if det.partial_cmp(&cutoff) != Some(std::cmp::Ordering::Greater) {
            if order == ReverseSequential {
                let v = ((y - cross * old[0]) / b).max(0.);
                return (Case::Sequential, [((x - cross * v) / a).max(0.), v]);
            }
            let quotient = (x - cross * old[1]) / a;
            let u = quotient.max(0.);
            let first = match order {
                StaleFirst => old[0],
                UnclampedFirst => quotient,
                _ => u,
            };
            return (Case::Sequential, [u, ((y - cross * first) / b).max(0.)]);
        }
        let interior = |direct, coupled| {
            if order == DivideInteriorTermsFirst {
                (direct / det) - (coupled / det)
            } else {
                (direct - coupled) / det
            }
        };
        let pair = [interior(b * x, cross * y), interior(a * y, cross * x)];
        let p = (x / a).max(0.);
        let q = (y / b).max(0.);
        let first = (if p == 0. { Case::Zero } else { Case::First }, [p, 0.]);
        let second = (if q == 0. { Case::Zero } else { Case::Second }, [0., q]);
        if order == BoundaryBeforeInterior && cross * p >= y {
            return first;
        }
        if pair.iter().all(|&j| j >= 0.) {
            return (Case::Interior, pair);
        }
        let test_second = if order == SecondBoundaryRule {
            SPATIAL
        } else {
            !SPATIAL
        };
        let accept_second = !test_second || cross * q >= x;
        if order == SecondBeforeFirst && accept_second {
            return second;
        }
        if cross * p >= y {
            return first;
        }
        if accept_second {
            return second;
        }
        (Case::NeitherBoundary, [0., 0.])
    }
}

#[test]
fn two_point_block_order_matches_the_stored_impulses() {
    let mut random = Mix(41);
    let mut seen = std::collections::BTreeSet::new();
    let mut orders = vec![
        HighDiagonalFirst,
        HighCouplingFirst,
        DiagonalMassLast,
        CouplingMassLast,
        FirstArmResponse,
        LowSpeedFirst,
        RawGapEnables,
        RawGapCoefficients,
        DistributeBias,
        CapEntireBias,
        LiftDuringImpact,
        OmitCoupledLoad,
        DecayFirst,
        GroupDeductions,
        SingleAddFirst,
        SingleDecayFirst,
        ProductBeforeCutoff,
        DivideInteriorTermsFirst,
        BoundaryBeforeInterior,
        SecondBeforeFirst,
        SecondBoundaryRule,
        ReverseSequential,
        StaleFirst,
        UnclampedFirst,
    ];
    if SPATIAL {
        orders.extend([
            SpeedDotZFirst,
            DiagonalDotZFirst,
            CouplingDotZFirst,
            UnitNormalMass,
            ResponseDotZFirst,
            NormalDotZFirst,
            IgnoreDiagonalSign,
        ]);
    }
    let mut refused = vec![0; orders.len()];
    for group in 0..128 {
        let faces = core::array::from_fn(|lane| Face::draw(&mut random, group, lane));
        let mut bodies = Vec::new();
        let rows = faces.map(|f| f.row(&mut bodies));
        let gaps = faces.map(Face::gaps);
        for relax in [false, true] {
            let [scalar, packed, seeded] = solve_block(&rows, &bodies, &gaps, H, relax);
            for (lane, f) in faces.iter().enumerate() {
                let (case, impulses) = f.reference(relax, Specified);
                let expected = impulses.map(f32::to_bits);
                assert_eq!(
                    scalar[lane], expected,
                    "scalar group {group}, lane {lane}, {case:?}"
                );
                assert_eq!(
                    packed[lane], expected,
                    "packed group {group}, lane {lane}, {case:?}"
                );
                if group == 0 && lane < 2 && !relax {
                    assert_eq!(expected, [0x32200000; 2]);
                    assert_ne!(seeded[lane], expected, "reordered cancellation passed");
                }
                if group == 1 {
                    assert_eq!(
                        case,
                        if SPATIAL {
                            Case::Second
                        } else {
                            Case::NeitherBoundary
                        }
                    );
                }
                for (&order, count) in orders.iter().zip(&mut refused) {
                    let changed = f.reference(relax, order).1.map(f32::to_bits);
                    if order == if SPATIAL { GroupDeductions } else { DecayFirst } {
                        assert_eq!(
                            changed, seeded[lane],
                            "seeded pack group {group}, lane {lane}"
                        );
                    }
                    *count += usize::from(changed != expected);
                }
                seen.insert(case);
            }
        }
    }
    assert_eq!(
        seen.len(),
        if SPATIAL { 8 } else { 9 },
        "exercised {seen:?}"
    );
    for (order, count) in orders.into_iter().zip(refused) {
        println!("{order:?}: {count}/1024");
        assert!(count > 0, "no stored pair detects {order:?}");
    }
}
