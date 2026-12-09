use super::{links, local, Hier, HierFault, WorldMatrix};
use crate::math::{Pose, Quat, Vec3};
use crate::pose::WorldPose;
use crate::world::World;
use exact_game_store::Entity;

fn posed(translation: Vec3, rotation: Quat, scale: Vec3) -> Pose {
    Pose {
        translation,
        rotation,
        scale,
    }
}

pub(super) fn finite(p: Pose) -> bool {
    let (t, r, s) = (p.translation, p.rotation, p.scale);
    [t.x, t.y, t.z, r.x, r.y, r.z, r.w, s.x, s.y, s.z]
        .iter()
        .all(|v| v.is_finite())
}

/// An affine map: its three columns, then its translation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Affine([Vec3; 4]);

/// Steps of the polar iteration at most. Each is the same arithmetic on every
/// architecture, so the step it stops at is too.
const POLAR_STEPS: usize = 24;

/// The cosine of the angle between two columns past which a product shears. A
/// product within it is a pose, and has no matrix.
const SHEAR: f32 = 1e-5;

/// How small a determinant may be beside the product of its columns' lengths and
/// still be inverted.
const SINGULAR: f32 = 1e-6;

impl Affine {
    fn of(p: Pose) -> Affine {
        let (r, s) = (p.rotation, p.scale);
        let axes = [(Vec3::X, s.x), (Vec3::Y, s.y), (Vec3::Z, s.z)];
        let [x, y, z] = axes.map(|(axis, s)| r.rotate(axis) * s);
        Affine([x, y, z, p.translation])
    }

    fn read(m: [[f32; 4]; 4]) -> Affine {
        Affine(m.map(|c| Vec3::new(c[0], c[1], c[2])))
    }

    fn linear(self, v: Vec3) -> Vec3 {
        let [x, y, z, _] = self.0;
        x * v.x + y * v.y + z * v.z
    }

    /// `self` after `o`.
    pub(super) fn mul(self, o: Affine) -> Affine {
        let [x, y, z, t] = o.0.map(|c| self.linear(c));
        Affine([x, y, z, t + self.0[3]])
    }

    /// The map with its linear part scaled by a power of two, and that power: its
    /// largest entry is then at least one and less than four, so no length, dot
    /// product or determinant of it overflows or loses its value below the
    /// smallest normal, and its directions are this map's exactly.
    fn scaled(self, hier: &Hier) -> (Affine, f32) {
        let [x, y, z, t] = self.0;
        let entries = [x, y, z].into_iter().flat_map(|c| [c.x, c.y, c.z]);
        let most = entries.fold(0.0f32, |most, v| most.max(v.abs()));
        if !most.is_finite() || most == 0.0 || hier.fault(HierFault::UnscaledDecomposition) {
            return (self, 1.0);
        }
        // An exponent field of 254 less the largest entry's: 2 to the power that
        // brings it to [1, 2), or to [2, 4) for one past the largest such power.
        let exponent = (254 - (most.to_bits() >> 23) as i32).clamp(1, 254);
        let k = f32::from_bits((exponent as u32) << 23);
        (Affine([x * k, y * k, z * k, t]), k)
    }

    pub(super) fn finite(self) -> bool {
        let entries = self.0.iter().flat_map(|c| [c.x, c.y, c.z]);
        entries.into_iter().all(f32::is_finite)
    }

    fn det(self) -> f32 {
        let [x, y, z, _] = self.0;
        x.dot(y.cross(z))
    }

    /// Whether the linear part has an inverse: its determinant is finite and not
    /// small beside the product of its columns' lengths.
    pub(super) fn invertible(self, hier: &Hier) -> bool {
        let s = self.scaled(hier).0;
        let [x, y, z, _] = s.0;
        let (d, size) = (s.det(), x.length() * y.length() * z.length());
        d.is_finite() && d.abs() > SINGULAR * size
    }

    /// Whether two columns are not at right angles: no pose is this map. A column
    /// within [`SHEAR`] of nothing, beside the longest, is a dead axis, square to
    /// every other.
    fn shears(self, hier: &Hier) -> bool {
        let [x, y, z, _] = self.scaled(hier).0 .0;
        let most = x.length().max(y.length()).max(z.length());
        let square = |a: Vec3, b: Vec3| {
            let (la, lb) = (a.length(), b.length());
            la.min(lb) <= SHEAR * most || a.dot(b).abs() <= SHEAR * la * lb
        };
        !(square(x, y) && square(y, z) && square(z, x))
    }

    /// The columns of the linear part's inverse, transposed.
    fn cofactors(self) -> [Vec3; 3] {
        let ([x, y, z, _], d) = (self.0, self.det());
        [y.cross(z) / d, z.cross(x) / d, x.cross(y) / d]
    }

    pub(super) fn inverse(self, hier: &Hier) -> Affine {
        let (s, k) = self.scaled(hier);
        let [a, b, c] = s.cofactors();
        let row = |f: fn(Vec3) -> f32| Vec3::new(f(a), f(b), f(c)) * k;
        let mut inverse = Affine([row(|v| v.x), row(|v| v.y), row(|v| v.z), Vec3::ZERO]);
        inverse.0[3] = -inverse.linear(self.0[3]);
        inverse
    }

    /// The nearest pose: a rotation, and the scale along its axes. A product that
    /// shears and has an inverse takes the rotation nearest it (its polar factor);
    /// any other takes its own ([`Affine::squared`]). A reflection is a negative
    /// scale on x.
    pub(super) fn nearest(self, hier: &Hier) -> Pose {
        let ([x, y, z, mut t], (n, k)) = (self.0, self.scaled(hier));
        if hier.fault(HierFault::FarScaleAtOrigin) && k < 1e-10 {
            t = Vec3::ZERO;
        }
        let flip = if n.det() < 0.0 { -1.0 } else { 1.0 };
        let r = Affine([n.0[0] * flip, n.0[1], n.0[2], t]);
        if hier.fault(HierFault::SingularIdentity) && !r.invertible(hier) {
            let scale = Vec3::new(x.length() * flip, y.length(), z.length());
            return posed(t, Quat::IDENTITY, scale);
        }
        let rotation = match r.shears(hier) && r.invertible(hier) {
            true => r.polar(),
            false => r.squared(),
        };
        let along = |axis, column: Vec3| rotation.rotate(axis).dot(column);
        let scale = Vec3::new(along(Vec3::X, x), along(Vec3::Y, y), along(Vec3::Z, z));
        posed(t, rotation, scale)
    }

    /// The polar factor, by Newton's iteration, of a map with a positive
    /// determinant.
    fn polar(mut self) -> Quat {
        for _ in 0..POLAR_STEPS {
            let ([p, q, s, t], [a, b, c]) = (self.0, self.cofactors());
            let next = Affine([(p + a) * 0.5, (q + b) * 0.5, (s + c) * 0.5, t]);
            if next == self {
                break;
            }
            self = next;
        }
        Quat::from_columns(self.0[0], self.0[1], self.0[2])
    }

    /// The rotation a map keeps, inverse or not: the longest column, the longest
    /// of the others made square to it, and their cross product. A dead axis keeps
    /// its zero; a map of rank one turns about the axis least along its column.
    fn squared(self) -> Quat {
        let longest = |skip: usize, v: &[Vec3; 3]| {
            let rest = (0..3).filter(|i| *i != skip);
            rest.reduce(|a, b| if v[b].length() > v[a].length() { b } else { a })
        };
        let columns = [self.0[0], self.0[1], self.0[2]];
        let a = longest(3, &columns).unwrap_or(0);
        let size = columns[a].length();
        if size.is_nan() || size == 0.0 {
            return Quat::IDENTITY;
        }
        let ua = columns[a] / size;
        let square = |v: Vec3| v - ua * ua.dot(v);
        let rest = columns.map(square);
        let b = longest(a, &rest).unwrap_or(0);
        let mut vb = rest[b];
        let left = vb.length();
        if left.is_nan() || left <= SHEAR * size {
            let axes = [Vec3::X, Vec3::Y, Vec3::Z];
            let along = |i: &usize| ua.dot(axes[*i]).abs();
            let least = (0..3).min_by(|i, j| along(i).total_cmp(&along(j)));
            vb = square(axes[least.unwrap_or(0)]);
        }
        let ub = vb / vb.length();
        let uk = if b == (a + 1) % 3 {
            ua.cross(ub)
        } else {
            ub.cross(ua)
        };
        let mut u = [Vec3::ZERO; 3];
        (u[a], u[b], u[3 - a - b]) = (ua, ub, uk);
        Quat::from_columns(u[0], u[1], u[2])
    }

    pub(super) fn columns(self) -> [[f32; 4]; 4] {
        let mut m = self.0.map(|c| [c.x, c.y, c.z, 0.0]);
        m[3][3] = 1.0;
        m
    }
}

/// A world pose as a walk carries it: the pose, and the matrix when the product
/// shears.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub(super) pose: Pose,
    pub(super) matrix: Option<Affine>,
}

pub(super) const ROOT: Frame = Frame {
    pose: Pose::IDENTITY,
    matrix: None,
};

impl Frame {
    /// The frame of a child of this one whose transform is `local`. A child with
    /// none has this frame, and passing it on is counted as a composition is. The
    /// transform's rotation is admitted at length one ([`Quat::unit`]).
    pub(super) fn child(self, local: Option<Pose>, hier: &Hier, root: bool) -> Frame {
        if local.is_some() || !hier.fault(HierFault::PassThroughUncounted) {
            hier.count(|c| c.compositions += 1);
        }
        let Some(mut local) = local else {
            return self;
        };
        if root {
            return Self::root(local, hier);
        }
        if !hier.fault(HierFault::RotationAsGiven) {
            local.rotation = local.rotation.unit();
        }
        let s = self.pose.scale;
        let even = s.x == s.y && s.y == s.z;
        let exact = self.matrix.is_none() && (even || local.rotation == Quat::IDENTITY);
        if exact || hier.fault(HierFault::PoseForShear) {
            let pose = self.pose.compose(local);
            return Frame { pose, matrix: None };
        }
        let matrix = self.affine().mul(Affine::of(local));
        let shears = matrix.shears(hier) || hier.fault(HierFault::ShearByStructure);
        Frame {
            pose: matrix.nearest(hier),
            matrix: shears.then_some(matrix),
        }
    }

    fn root(local: Pose, hier: &Hier) -> Frame {
        let pose = if hier.fault(HierFault::RotationAsGiven) {
            Pose::IDENTITY.compose(local)
        } else {
            local.admitted()
        };
        Frame { pose, matrix: None }
    }

    pub(super) fn affine(self) -> Affine {
        self.matrix.unwrap_or(Affine::of(self.pose))
    }

    /// The frame the step left on an entity, or the world's for none.
    pub(super) fn stored(w: &World, e: Option<Entity>) -> Frame {
        let Some(e) = e else {
            return ROOT;
        };
        if links(w, e).parent.is_none() {
            return local(w, e).map_or(ROOT, |p| Self::root(p, &w.hier));
        }
        let matrix = w.store.get::<WorldMatrix>(e).map(|m| Affine::read(m.0));
        let pose = w.store.require::<WorldPose>(e).0;
        Frame { pose, matrix }
    }
}
