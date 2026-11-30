//! A torque-free drift carries the momentum after the last impulse. The pose
//! follows one Cayley rotation so sweep samples and the accepted endpoint
//! lie on the same arc, including when an impact cuts the arc short.
use super::*;
use exact_game_physics_core::wide::{rotate_unit as rotate, Point};

#[derive(Clone, Copy, Default)]
pub(super) struct Turn {
    pub rate: V,
    momentum: Option<Point>,
}

type Tensor = [Point; 3];

fn product(t: Tensor, v: Point) -> Point {
    Point(t.map(|row| row.dot(v)))
}

fn tensor([x, y, z, a, b, c]: Mat3Sym) -> Tensor {
    [[x, a, b], [a, y, c], [b, c, z]].map(|r| Point(r.map(f64::from)))
}

fn cofactors([x, y, z]: Tensor) -> Tensor {
    [y.cross(z), z.cross(x), x.cross(y)]
}

/// Restrict spin to the support axis while preserving the component of angular
/// momentum along it. The determinant cancels in the ratio of inertia products.
pub(super) fn normal_spin(body: &Body, normal: V) -> V {
    if body.spin == V::ZERO || normal == V::ZERO {
        return V::ZERO;
    }
    let [x, y, z, a, b, c] = body.mass.inv_inertia;
    if x == y && y == z && [a, b, c] == [0.; 3] {
        return if x > 0. {
            normal * (body.spin.dot(normal) / normal.dot(normal))
        } else {
            V::ZERO
        };
    }
    let local = body.rot.inverse();
    let mut n = rotate(local, normal.into());
    let w = rotate(local, body.spin.into());
    let inverse = tensor(body.mass.inv_inertia);
    let adj = cofactors(inverse);
    let axis = if body.axes != Axes::Singular {
        product(adj, n)
    } else {
        // A locked axis cannot turn. In rank two the cofactor matrix spans
        // the null space. On the remaining plane the inverse is proportional
        // to trace(B) times identity minus B. Rank one has a single free axis.
        let null = adj
            .into_iter()
            .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
            .unwrap();
        if null != Point::ZERO {
            if n.dot(null).abs() > 8. * f64::from(f32::EPSILON) * null.length() {
                return V::ZERO;
            }
            n = n - null * (n.dot(null) / null.length_squared());
            n * (f64::from(x) + f64::from(y) + f64::from(z)) - product(inverse, n)
        } else {
            let bn = product(inverse, n);
            if bn == Point::ZERO
                || n.cross(bn).length() > 8. * f64::from(f32::EPSILON) * bn.length()
            {
                return V::ZERO;
            }
            n = bn * (n.dot(bn) / bn.length_squared());
            n
        }
    };
    let denom = n.dot(axis);
    if denom > 0. {
        let free = if body.axes == Axes::Singular {
            rotate(body.rot, n)
        } else {
            Point::from(normal)
        };
        (free * (w.dot(axis) / denom)).to_vec()
    } else {
        V::ZERO
    }
}

fn isotropic([x, y, z, a, b, c]: Mat3Sym) -> bool {
    // The axial and transverse formulas for one sphere can round apart.
    // For a diagonal tensor this spread bounds relative momentum drift at
    // *every* orientation when the body turns about a fixed world spin.
    let low = x.min(y).min(z);
    a == 0. && b == 0. && c == 0. && x.max(y).max(z) - low <= (2. * f32::EPSILON) * low
}

fn row_norm(a: Tensor) -> f64 {
    a.into_iter()
        .map(|row| row.0.into_iter().map(f64::abs).sum::<f64>())
        .fold(0., f64::max)
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Axes {
    Free,
    Steady,
    #[default]
    Singular,
}

impl Axes {
    pub fn of(i: Mat3Sym) -> Self {
        let [x, y, z, a, b, c] = i;
        // Below binary32 precision in reciprocal condition number, solving for
        // momentum amplifies the rounding of a saved spin. Soft locks preserve
        // the declared spin. Null axes require projection.
        let (small, large) = if [a, b, c] == [0.; 3] {
            (f64::from(x.min(y).min(z)), f64::from(x.max(y).max(z)))
        } else {
            let t = tensor(i);
            let adj = cofactors(t);
            (t[0].dot(adj[0]).abs(), row_norm(t) * row_norm(adj))
        };
        if small == 0. {
            Self::Singular
        } else if small <= f64::from(f32::EPSILON) * large || isotropic(i) {
            Self::Steady
        } else {
            Self::Free
        }
    }
}

struct FreeSpin {
    a: Tensor,
    w: Point,
    m: Point,
    momentum: Point,
}

impl FreeSpin {
    fn of(body: &Body) -> Option<Self> {
        if body.axes != Axes::Free || body.spin == V::ZERO {
            return None;
        }
        let a = tensor(body.mass.inv_inertia);
        let w = rotate(body.rot.inverse(), body.spin.into());
        let held = body.momentum.and_then(|l| {
            let m = rotate(body.rot.inverse(), l);
            (rotate(body.rot, product(a, m)).to_vec() == body.spin).then_some((m, l))
        });
        let (m, momentum) = held.unwrap_or_else(|| {
            let adj = cofactors(a);
            let m = product(adj, w) / a[0].dot(adj[0]);
            (m, rotate(body.rot, m))
        });
        (m.cross(w) != Point::ZERO).then_some(Self { a, w, m, momentum })
    }
}

// Twice the energy times an upper bound on the largest inverse moment
// bounds the squared speed throughout a free arc.
pub(super) fn speed_bound(body: &Body) -> f32 {
    match FreeSpin::of(body) {
        Some(free) => (free.w.dot(free.m) * row_norm(free.a)).sqrt() as f32,
        None => body.spin.length(),
    }
}

impl Turn {
    pub fn straight(rate: V) -> Self {
        Self {
            rate,
            momentum: None,
        }
    }

    pub fn new(body: &Body, h: f32) -> Self {
        if h == 0. {
            return Self::straight(body.spin);
        }
        let Some(FreeSpin { a, w, m, momentum }) = FreeSpin::of(body) else {
            return Self::straight(body.spin);
        };
        // In the body frame the midpoint u satisfies
        // u - m = (h/2) u × A u. The Cayley rotation about A u then carries
        // m to 2u - m in the new frame, preserving both |m| and m·A m.
        let half = 0.5 * f64::from(h);
        let mut u = m;
        let mut rate = m * (m.dot(w) / m.dot(m));
        for _ in 0..5 {
            let mid = product(a, u);
            let residual = (m - u) + u.cross(mid) * half;
            if residual.length_squared() <= 1e-26 * m.length_squared() {
                rate = mid;
                break;
            }
            let columns = [V::X, V::Y, V::Z].map(Point::from);
            let jac = std::array::from_fn(|i| {
                columns[i] - (columns[i].cross(mid) + u.cross(a[i])) * half
            });
            let cof = cofactors(jac);
            u = u + product(cof, residual) / jac[0].dot(cof[0]);
        }
        // When a very large turn cannot resolve the midpoint, rotation about
        // momentum itself preserves both invariants and bounds the work.
        Self {
            rate: rotate(body.rot, rate).to_vec(),
            momentum: Some(momentum),
        }
    }

    pub fn finish(self, body: &mut Body) {
        body.momentum = self.momentum;
        if let Some(l) = self.momentum {
            let m = rotate(body.rot.inverse(), l);
            body.spin = rotate(body.rot, product(tensor(body.mass.inv_inertia), m)).to_vec();
        }
    }
}

#[cfg(test)]
#[path = "../tests/architecture/free.rs"]
mod family;

#[test]
fn seeded_constant_spin_fails_the_torque_free_family() {
    let (momentum, returns) = family::read_family(1000, |w| {
        w.capability_mut::<Physics3D>()
            .state
            .2
            .ccd
            .constant_spin_seed = true;
    })
    .unwrap_err();
    assert!((0.37..0.38).contains(&momentum), "{momentum}");
    assert_eq!(returns, 0);
}

#[test]
fn clamp_law_a_nearly_free_normal_has_no_locked_spin() {
    for inverse in [[1., 2., 0., 0., 0., 0.], [1., 0., 0., 0., 0., 0.], [0.; 6]] {
        let mut b = Body::default();
        b.rot = Quat::IDENTITY;
        b.mass.inv_inertia = inverse;
        b.axes = Axes::of(inverse);
        b.spin = V::X;
        let spin = normal_spin(&b, V::new(1., 0., 4e-7));
        assert_eq!(spin.z, 0.);
        assert_eq!(spin.x, f32::from(inverse[0] != 0.));
    }
}
