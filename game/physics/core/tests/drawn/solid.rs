//! Solids placed in binary64 from published binary32 poses: distances,
//! depths and the flights a law compares a step with. Nothing here reads
//! the tiers' geometry or the tree's replay judge.

pub type V = [f64; 3];

pub fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn mul(a: V, s: f64) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn len(a: V) -> f64 {
    dot(a, a).sqrt()
}
pub fn unit(a: V) -> V {
    let l = len(a);
    if l > 0. {
        mul(a, 1. / l)
    } else {
        a
    }
}
pub fn wide(a: [f32; 3]) -> V {
    [a[0] as f64, a[1] as f64, a[2] as f64]
}

/// A rigid placement: a centre and the images of the three axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub c: V,
    pub r: [V; 3],
}

impl Frame {
    pub const IDENTITY: Self = Self {
        c: [0.; 3],
        r: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    };
    /// From a translation and a quaternion `[x, y, z, w]`, normalized here.
    pub fn of(t: [f32; 3], q: [f32; 4]) -> Self {
        let [x, y, z, w] = [q[0] as f64, q[1] as f64, q[2] as f64, q[3] as f64];
        let s = 2. / (x * x + y * y + z * z + w * w);
        Self {
            c: wide(t),
            r: [
                [
                    1. - s * (y * y + z * z),
                    s * (x * y + z * w),
                    s * (x * z - y * w),
                ],
                [
                    s * (x * y - z * w),
                    1. - s * (x * x + z * z),
                    s * (y * z + x * w),
                ],
                [
                    s * (x * z + y * w),
                    s * (y * z - x * w),
                    1. - s * (x * x + y * y),
                ],
            ],
        }
    }
    pub fn turn(&self, p: V) -> V {
        add(
            add(mul(self.r[0], p[0]), mul(self.r[1], p[1])),
            mul(self.r[2], p[2]),
        )
    }
    pub fn place(&self, p: V) -> V {
        add(self.c, self.turn(p))
    }
    pub fn inward(&self, p: V) -> V {
        let d = sub(p, self.c);
        [dot(self.r[0], d), dot(self.r[1], d), dot(self.r[2], d)]
    }
    pub fn compose(&self, l: &Frame) -> Frame {
        Frame {
            c: self.place(l.c),
            r: [self.turn(l.r[0]), self.turn(l.r[1]), self.turn(l.r[2])],
        }
    }
}

/// One convex piece of a body, or one face of a one-sided surface.
#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    /// A ball, or a capsule along its own y: radius and half height.
    Round(f64, f64),
    Box(V),
    /// A segment (two points) or a triangle (three), front along `normal`.
    Face(Vec<V>, V),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub form: Form,
    pub at: Frame,
}

fn golden(mut lo: f64, mut hi: f64, turns: usize, f: &mut dyn FnMut(f64) -> f64) -> (f64, f64) {
    // A convex function of one variable: its least value over an interval.
    let k = 0.381_966_011_250_105;
    let (mut a, mut b) = (lo + k * (hi - lo), hi - k * (hi - lo));
    let (mut fa, mut fb) = (f(a), f(b));
    for _ in 0..turns {
        if fa <= fb {
            hi = b;
            b = a;
            fb = fa;
            a = lo + k * (hi - lo);
            fa = f(a);
        } else {
            lo = a;
            a = b;
            fa = fb;
            b = hi - k * (hi - lo);
            fb = f(b);
        }
    }
    let ends = [(f(lo), lo), (fa, a), (fb, b), (f(hi), hi)];
    let best = ends
        .iter()
        .fold(ends[0], |m, e| if e.0 < m.0 { *e } else { m });
    (best.0, best.1)
}

fn to_segment(p: V, a: V, b: V) -> V {
    let d = sub(b, a);
    let l = dot(d, d);
    let t = if l > 0. {
        (dot(sub(p, a), d) / l).clamp(0., 1.)
    } else {
        0.
    };
    add(a, mul(d, t))
}

impl Piece {
    pub fn face(&self) -> bool {
        matches!(self.form, Form::Face(..))
    }
    /// The core of a round piece and its radius.
    fn core(&self) -> Option<(V, V, f64)> {
        match self.form {
            Form::Round(r, h) => Some((self.at.place([0., -h, 0.]), self.at.place([0., h, 0.]), r)),
            _ => None,
        }
    }
    pub fn centre(&self) -> V {
        self.at.c
    }
    /// The largest ball about the centre that the piece contains.
    pub fn inradius(&self) -> f64 {
        match &self.form {
            Form::Round(r, _) => *r,
            Form::Box(h) => h[0].min(h[1]).min(h[2]),
            Form::Face(..) => 0.,
        }
    }
    /// The nearest point of a face to `p`, in the world.
    fn nearest_on_face(&self, p: V) -> V {
        let Form::Face(pts, n) = &self.form else {
            unreachable!()
        };
        let w: Vec<V> = pts.iter().map(|q| self.at.place(*q)).collect();
        if w.len() == 2 {
            return to_segment(p, w[0], w[1]);
        }
        let n = self.at.turn(*n);
        let foot = sub(p, mul(n, dot(sub(p, w[0]), n)));
        let inside = (0..3).all(|i| {
            let e = sub(w[(i + 1) % 3], w[i]);
            dot(cross(e, sub(foot, w[i])), n) >= 0.
        });
        if inside {
            return foot;
        }
        (0..3)
            .map(|i| to_segment(p, w[i], w[(i + 1) % 3]))
            .min_by(|a, b| len(sub(*a, p)).total_cmp(&len(sub(*b, p))))
            .unwrap()
    }
    /// Signed distance from `p` to the piece: negative inside a convex piece,
    /// never negative for a face.
    pub fn distance(&self, p: V) -> f64 {
        match &self.form {
            Form::Round(r, h) => {
                let a = self.at.place([0., -h, 0.]);
                let b = self.at.place([0., *h, 0.]);
                len(sub(p, to_segment(p, a, b))) - r
            }
            Form::Box(h) => {
                let q = self.at.inward(p);
                let d = [q[0].abs() - h[0], q[1].abs() - h[1], q[2].abs() - h[2]];
                let out = len([d[0].max(0.), d[1].max(0.), d[2].max(0.)]);
                out + d[0].max(d[1]).max(d[2]).min(0.)
            }
            Form::Face(..) => len(sub(p, self.nearest_on_face(p))),
        }
    }
    /// The unit direction in which `distance` grows fastest at `p`.
    pub fn away(&self, p: V) -> V {
        match &self.form {
            Form::Round(_, h) => {
                let a = self.at.place([0., -h, 0.]);
                let b = self.at.place([0., *h, 0.]);
                unit(sub(p, to_segment(p, a, b)))
            }
            Form::Box(h) => {
                let q = self.at.inward(p);
                let d = [q[0].abs() - h[0], q[1].abs() - h[1], q[2].abs() - h[2]];
                let mut g = [0.; 3];
                if d.iter().any(|x| *x > 0.) {
                    for i in 0..3 {
                        g[i] = d[i].max(0.) * q[i].signum();
                    }
                } else {
                    let i = (0..3).max_by(|i, j| d[*i].total_cmp(&d[*j])).unwrap();
                    g[i] = q[i].signum();
                }
                self.at.turn(unit(g))
            }
            Form::Face(_, n) => self.at.turn(*n),
        }
    }
    /// Height of `p` over a face's plane, along its front normal.
    pub fn height(&self, p: V) -> f64 {
        let Form::Face(pts, n) = &self.form else {
            unreachable!()
        };
        dot(sub(p, self.at.place(pts[0])), self.at.turn(*n))
    }
    /// How far within the face the foot of `p` on its plane lies: negative
    /// when `p` does not stand over the face, and unbounded over a triangle.
    pub fn over(&self, p: V) -> f64 {
        let Form::Face(pts, n) = &self.form else {
            unreachable!()
        };
        let foot = sub(p, mul(self.at.turn(*n), self.height(p)));
        if len(sub(foot, self.nearest_on_face(foot))) > 1e-9 * (1. + len(foot)) {
            return -1.;
        }
        if pts.len() != 2 {
            return f64::INFINITY;
        }
        pts.iter()
            .map(|q| len(sub(foot, self.at.place(*q))))
            .fold(f64::INFINITY, f64::min)
    }
    /// The face's corners, in the world.
    pub fn corners(&self) -> Vec<V> {
        let Form::Face(pts, _) = &self.form else {
            unreachable!()
        };
        pts.iter().map(|q| self.at.place(*q)).collect()
    }
    /// Whether the segment from `a` (in front) to `b` (behind) passes through the face.
    pub fn crossed(&self, a: V, b: V) -> bool {
        let (ha, hb) = (self.height(a), self.height(b));
        if !(ha > 0. && hb <= 0.) {
            return false;
        }
        let hit = add(a, mul(sub(b, a), ha / (ha - hb)));
        len(sub(hit, self.nearest_on_face(hit))) <= 1e-9 * (1. + len(hit))
    }
    /// Points of a box: corners, edge and face middles and the centre. A
    /// planar scene keeps the middle layer alone.
    fn samples(&self, planar: bool) -> Vec<V> {
        let Form::Box(h) = &self.form else {
            return vec![self.at.c];
        };
        let mut out = Vec::new();
        for i in -1..=1 {
            for j in -1..=1 {
                for k in if planar { 0..=0 } else { -1..=1 } {
                    out.push(
                        self.at
                            .place([i as f64 * h[0], j as f64 * h[1], k as f64 * h[2]]),
                    );
                }
            }
        }
        out
    }
}

/// The least of `other.distance` over this piece's material moved by `s * flight`,
/// `s` in `[0, 1]`; with the point of this piece that attains it. Exact for a
/// round piece against a convex one, a sampled upper bound for a box.
fn least(piece: &Piece, other: &Piece, flight: V, planar: bool) -> (f64, V) {
    let still = len(flight) == 0.;
    let along = |p: V| -> (f64, V) {
        if still {
            return (other.distance(p), p);
        }
        let (d, s) = golden(0., 1., 48, &mut |s| other.distance(add(p, mul(flight, s))));
        (d, add(p, mul(flight, s)))
    };
    if let Some((a, b, r)) = piece.core() {
        let on = |t: f64| add(a, mul(sub(b, a), t));
        let t = if a == b {
            0.
        } else {
            golden(0., 1., 48, &mut |t| along(on(t)).0).1
        };
        let (d, p) = along(on(t));
        return (d - r, p);
    }
    piece
        .samples(planar)
        .into_iter()
        .map(along)
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .unwrap()
}

/// Two boxes by separating axes: the largest separation over the face
/// normals and, in space, the crossed edges, with `a` moved by `offset`.
/// Exact as a depth when they overlap; when apart, no more than their distance.
fn boxes(a: &Piece, b: &Piece, offset: V, planar: bool) -> (f64, V) {
    let (Form::Box(ha), Form::Box(hb)) = (&a.form, &b.form) else {
        unreachable!()
    };
    let d = sub(sub(b.at.c, a.at.c), offset);
    let mut axes: Vec<V> = Vec::new();
    for i in 0..if planar { 2 } else { 3 } {
        axes.extend([a.at.r[i], b.at.r[i]]);
        for j in 0..if planar { 0 } else { 3 } {
            let c = cross(a.at.r[i], b.at.r[j]);
            if len(c) > 1e-9 {
                axes.push(unit(c));
            }
        }
    }
    let mut best = (f64::NEG_INFINITY, [0.; 3]);
    for l in axes {
        let reach = |p: &Piece, h: &V| (0..3).map(|i| h[i] * dot(p.at.r[i], l).abs()).sum::<f64>();
        let along = dot(d, l);
        let apart = along.abs() - reach(a, ha) - reach(b, hb);
        if apart > best.0 {
            best = (apart, mul(l, if along > 0. { -1. } else { 1. }));
        }
    }
    best
}

/// The least signed distance to a convex `piece` over the points of `face`,
/// from either side, as the piece moves by `flight`: negative by the depth
/// the face cuts into it.
pub fn cut(piece: &Piece, face: &Piece, flight: V) -> f64 {
    let Form::Face(points, _) = &face.form else {
        unreachable!()
    };
    let w: Vec<V> = points.iter().map(|q| face.at.place(*q)).collect();
    let on = |u: f64, v: f64| {
        let p = add(w[0], mul(sub(w[1], w[0]), u));
        match w.get(2) {
            Some(c) => add(p, mul(sub(*c, w[0]), v * (1. - u))),
            None => p,
        }
    };
    let moves = len(flight) > 0.;
    let turns = if moves || w.len() == 3 { 26 } else { 48 };
    let over = |s: f64| {
        let at = |u: f64, v: f64| piece.distance(sub(on(u, v), mul(flight, s)));
        golden(0., 1., turns, &mut |u| {
            if w.len() == 3 {
                golden(0., 1., turns, &mut |v| at(u, v)).0
            } else {
                at(u, 0.)
            }
        })
        .0
    };
    if moves {
        golden(0., 1., turns, &mut |s| over(s)).0
    } else {
        over(0.)
    }
}

/// How the two pieces stand: the gap between them (negative: the depth of
/// one's material in the other), and the unit normal from `b` toward `a`
/// at the nearest material. `flight` moves `a` relative to `b`, and the
/// answer is the least gap along it.
pub fn gap(a: &Piece, b: &Piece, flight: V, planar: bool) -> (f64, V) {
    if b.face() {
        let Form::Face(_, n) = &b.form else {
            unreachable!()
        };
        let mut d = least(a, b, flight, planar).0;
        if matches!(a.form, Form::Box(_)) {
            // A face's end can stand nearest a box's side, between its sampled points.
            d = d.min(cut(a, b, flight));
        }
        return (d, b.at.turn(*n));
    }
    if a.face() {
        let (d, n) = gap(b, a, mul(flight, -1.), planar);
        return (d, mul(n, -1.));
    }
    if matches!((&a.form, &b.form), (Form::Box(_), Form::Box(_))) {
        let at = |s: f64| boxes(a, b, mul(flight, s), planar);
        let s = if len(flight) > 0. {
            golden(0., 1., 48, &mut |s| at(s).0).1
        } else {
            0.
        };
        return at(s);
    }
    let (da, pa) = least(a, b, flight, planar);
    let (db, pb) = least(b, a, mul(flight, -1.), planar);
    if da <= db {
        (da, b.away(pa))
    } else {
        (db, mul(a.away(pb), -1.))
    }
}

/// The least-change velocity from `v` that closes on none of the planes:
/// `dot(u, n) >= speed` for each `(n, speed)`. `None` when no velocity
/// satisfies them all by the margin.
pub fn project(v: V, planes: &[(V, f64)], margin: f64) -> Option<V> {
    let ok = |u: V| {
        planes
            .iter()
            .all(|(n, c)| dot(u, *n) >= c + margin * (1. + c.abs()) - 1e-9 * (1. + len(u)))
    };
    let mut best: Option<V> = None;
    let mut offer = |u: V| {
        if ok(u) && best.is_none_or(|b| len(sub(u, v)) < len(sub(b, v))) {
            best = Some(u);
        }
    };
    offer(v);
    let k = planes.len();
    let bound = |i: usize| planes[i].1 + margin * (1. + planes[i].1.abs());
    for i in 0..k {
        let n = planes[i].0;
        offer(add(v, mul(n, bound(i) - dot(v, n))));
        for j in i + 1..k {
            // Two planes: move within their span.
            let m = planes[j].0;
            let g = dot(n, m);
            let det = 1. - g * g;
            if det < 1e-9 {
                continue;
            }
            let (ri, rj) = (bound(i) - dot(v, n), bound(j) - dot(v, m));
            let (x, y) = ((ri - g * rj) / det, (rj - g * ri) / det);
            offer(add(v, add(mul(n, x), mul(m, y))));
            for (l, third) in planes.iter().enumerate().skip(j + 1) {
                // Three independent planes fix the velocity.
                let o = third.0;
                let vol = dot(n, cross(m, o));
                if vol.abs() < 1e-9 {
                    continue;
                }
                let u = add(
                    add(mul(cross(m, o), bound(i)), mul(cross(o, n), bound(j))),
                    mul(cross(n, m), bound(l)),
                );
                offer(mul(u, 1. / vol));
            }
        }
    }
    best
}
