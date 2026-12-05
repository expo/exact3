use super::*;

/// Two capsules are parallel within one percent of their axial lengths.
const AXIAL_SLOPE: f32 = 0.01;
/// A capsule tilted from a face by at most 30 degrees (its farther end within
/// half its core's length of the face's plane) clips its core to the face, a
/// point at each end: the farther end has its own point before it lands.
const FACE_TILT: f32 = 0.5;
pub(super) const SPAN_END: u32 = 0x4000_0000;

/// Clip a core segment against the inward plane of one footprint edge.
pub(super) fn clip_interval(span: &mut [f32; 2], [a, b]: [f32; 2]) {
    if a < 0. && b < 0. {
        *span = [1., 0.];
    } else if a < 0. {
        span[0] = span[0].max(a / (a - b));
    } else if b < 0. {
        span[1] = span[1].min(a / (a - b));
    }
}

pub(super) fn spans_face(axis: V, normal: V) -> bool {
    axis != V::ZERO && axis.dot(normal).abs() <= FACE_TILT * axis.length()
}

pub(super) fn core(g: &Geometry) -> ([V; 2], f32) {
    let Kind::Round { radius, half } = g.kind else {
        unreachable!()
    };
    (
        [g.centre - g.axes[1] * half, g.centre + g.axes[1] * half],
        radius,
    )
}
#[inline]
pub(super) fn closest(p: V, [a, b]: [V; 2]) -> V {
    let d = b - a;
    if d == V::ZERO {
        a
    } else {
        a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.)
    }
}
pub(super) fn segments([a, b]: [V; 2], [c, d]: [V; 2]) -> (V, V) {
    let u = b - a;
    if u == V::ZERO {
        return (a, closest(a, [c, d]));
    }
    let v = d - c;
    let w = a - c;
    let aa = u.dot(u);
    let bb = u.dot(v);
    let cc = v.dot(v);
    if cc == 0. {
        return (closest(c, [a, b]), c);
    }
    let den = aa * cc - bb * bb;
    let t = if den > 1e-8 * aa * cc {
        ((bb * v.dot(w) - cc * u.dot(w)) / den).clamp(0., 1.)
    } else {
        0.
    };
    let q = closest(a + u * t, [c, d]);
    (closest(q, [a, b]), q)
}
pub(super) fn pair(a: &Geometry, b: &Geometry, last: V) -> Patch {
    let (ac, ar) = core(a);
    let (bc, br) = core(b);
    let (p, q) = segments(ac, bc);
    let n = if p != q {
        (q - p).normalize_or_zero()
    } else if last != V::ZERO {
        last
    } else {
        let delta = b.centre - a.centre;
        if delta == V::ZERO {
            V::X
        } else {
            delta.normalize_or_zero()
        }
    };
    let da = ac[1] - ac[0];
    let db = bc[1] - bc[0];
    let aa = da.length_squared();
    let bb = db.length_squared();
    if aa > 0. && bb > 0. && da.cross(db).length_squared() <= AXIAL_SLOPE * AXIAL_SLOPE * aa * bb {
        let t = da / exact_game_math::sqrt(aa);
        let [u, v] = bc.map(|p| (p - ac[0]).dot(t));
        let lo = 0.0f32.max(u.min(v));
        let hi = exact_game_math::sqrt(aa).min(u.max(v));
        if hi - lo > 1e-5 && n.dot(t).abs() <= AXIAL_SLOPE {
            let point = |along, end| {
                let p = ac[0] + t * along;
                let q = closest(p, bc);
                Witness {
                    a: p + n * ar,
                    b: q - n * br,
                    feature: [SPAN_END | end, 0],
                }
            };
            return Patch::two(n, [point(lo, 0), point(hi, 1)]);
        }
    }
    Patch::single(n, p + n * ar, q - n * br, [0, 0])
}

#[derive(Copy, Clone, Default)]
struct Support {
    a: V,
    b: V,
    ids: [u32; 2],
}
impl Support {
    fn diff(self) -> V {
        self.a - self.b
    }
}
#[derive(Default)]
struct Simplex {
    v: [Support; 4],
    count: usize,
}
// Closest projections onto the affine spans of all nonempty simplex faces.
impl Simplex {
    fn reduce(&mut self) -> Option<Support> {
        let mut best = f32::INFINITY;
        let mut mask = 0;
        let mut witness = Support::default();
        for subset in 1u8..1 << self.count {
            let mut ids = [0; 4];
            let mut n = 0;
            for i in 0..self.count {
                if subset & (1 << i) != 0 {
                    ids[n] = i;
                    n += 1
                }
            }
            let [p, q, r, s] = ids.map(|i| self.v[i].diff());
            let (u, v, w) = (q - p, r - p, s - p);
            let weights = match n {
                1 => [1., 0., 0., 0.],
                2 => {
                    let t = -p.dot(u) / u.dot(u);
                    [1. - t, t, 0., 0.]
                }
                3 => {
                    let normal = u.cross(v);
                    let den = normal.length_squared();
                    let t = (-p).cross(v).dot(normal) / den;
                    let z = u.cross(-p).dot(normal) / den;
                    [1. - t - z, t, z, 0.]
                }
                _ => {
                    let den = u.dot(v.cross(w));
                    let t = (-p).dot(v.cross(w)) / den;
                    let z = u.dot((-p).cross(w)) / den;
                    let h = u.dot(v.cross(-p)) / den;
                    [1. - t - z - h, t, z, h]
                }
            };
            if !weights[..n].iter().all(|&x| x >= 0. && x.is_finite()) {
                continue;
            }
            if n == 4 {
                return None;
            }
            let mut hit = Support {
                ids: self.v[ids[0]].ids,
                ..Default::default()
            };
            for i in 0..n {
                let a = self.v[ids[i]];
                hit.a += a.a * weights[i];
                hit.b += a.b * weights[i];
            }
            let d = hit.diff().length_squared();
            if d < best {
                best = d;
                mask = subset;
                witness = hit
            }
        }
        let mut len = 0;
        for i in 0..self.count {
            if mask & (1 << i) != 0 {
                self.v[len] = self.v[i];
                len += 1
            }
        }
        self.count = len;
        (len > 0).then_some(witness)
    }
}
fn gjk(segment: [V; 2], b: &Geometry, r: f32, cap: usize) -> Option<Patch> {
    let support = |n: V| {
        let i = usize::from((segment[1] - segment[0]).dot(n) > 0.);
        let j = b.support(-n);
        Support {
            a: segment[i],
            b: b.point(j),
            ids: [i as u32, j],
        }
    };
    let eps = 1e-6 * (b.reach(b.centre) + (segment[1] - segment[0]).length() * 0.5 + r).max(1.);
    let mut simplex = Simplex::default();
    simplex.v[0] = support(V::X);
    simplex.count = 1;
    for _ in 0..cap {
        let hit = simplex.reduce()?;
        let upper = hit.diff().length();
        if upper <= eps {
            return None;
        }
        let n = -hit.diff() / upper;
        let next = support(n);
        let lower = -next.diff().dot(n);
        if lower > 0. && upper - lower <= eps {
            return Some(Patch {
                lower_bound: Some(lower - r),
                ..Patch::single(n, hit.a + n * r, hit.b, hit.ids)
            });
        }
        if simplex.v[..simplex.count].iter().any(|s| s.ids == next.ids) {
            return None;
        }
        simplex.v[simplex.count] = next;
        simplex.count += 1;
    }
    None
}
pub(super) fn against(a: &Geometry, b: &Geometry, cap: usize) -> Patch {
    let (segment, r) = core(a);
    let hull = matches!(b.kind, Kind::Hull(_));
    if hull {
        if let Some(p) = gjk(segment, b, r, cap) {
            return face_span(segment, r, b, p);
        }
    } else if segment[0] == segment[1] {
        let Kind::Box(h) = b.kind else { unreachable!() };
        let p = segment[0];
        let local = b.inverse_rotate(p - b.centre);
        let nearest = minv(maxv(local, -h), h);
        if nearest != local {
            let q = b.vertex(nearest);
            let n = (q - p).normalize_or_zero();
            return Patch::single(n, p + n * r, q, [0, b.support(-n)]);
        }
    }
    let mut best = f32::NEG_INFINITY;
    let mut out = Patch::default();
    for i in 0..b.face_count() {
        let normal = b.normal(i);
        let origin = b.point(b.face(i)[0]);
        let j = usize::from((segment[1] - segment[0]).dot(normal) < 0.);
        let p = segment[j];
        let d = (p - origin).dot(normal);
        if d > best {
            best = d;
            out = Patch::single(
                -normal,
                p - normal * r,
                p - normal * d,
                [j as u32, 0x80000000 | i as u32],
            );
        }
    }
    for (i, e) in b.edges().iter().enumerate() {
        let (p, q) = segments(segment, [b.point(e[0]), b.point(e[1])]);
        let n = (q - p).normalize_or_zero();
        if n == V::ZERO {
            continue;
        }
        let extreme = b.point(b.support(-n));
        let separation =
            (extreme - p).dot(n) - (segment[1] - p).dot(n).max((segment[0] - p).dot(n));
        if separation > best && (q - extreme).dot(n).abs() < 1e-5 {
            best = separation;
            out = Patch::single(n, p + n * r, q, [0, 0x40000000 | i as u32]);
        }
    }
    out.degraded = hull;
    face_span(segment, r, b, out)
}

fn face_span(segment: [V; 2], radius: f32, b: &Geometry, base: Patch) -> Patch {
    let axis = segment[1] - segment[0];
    if axis == V::ZERO {
        return base;
    }
    let face = b.incident(base.n);
    let normal = b.normal(face);
    if normal.dot(base.n) > -0.9999 || !spans_face(axis, normal) {
        return base;
    }
    let corners = b.face(face);
    let origin = b.point(corners[0]);
    let mut span = [0., 1.];
    for i in 0..corners.len() {
        let p = b.point(corners[i]);
        let q = b.point(corners[(i + 1) % corners.len()]);
        let inward = normal.cross(q - p);
        clip_interval(&mut span, segment.map(|c| inward.dot(c - p)));
    }
    if (span[1] - span[0]) * axis.length() <= 1e-5 {
        return base;
    }
    let point = |t, end| {
        let p = segment[0] + axis * t;
        let q = p - normal * (p - origin).dot(normal);
        Witness {
            a: p - normal * radius,
            b: q,
            feature: [SPAN_END | end, clip::feature(b, face, q)],
        }
    };
    let heights = segment.map(|p| (p - origin).dot(normal));
    Patch {
        lower_bound: Some(heights[0].min(heights[1]) - radius),
        degraded: base.degraded,
        ..Patch::two(-normal, [point(span[0], 0), point(span[1], 1)])
    }
}
