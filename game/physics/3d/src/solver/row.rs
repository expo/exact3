use super::*;

pub(crate) fn disk(v: [f32; 2], limit: f32) -> [f32; 2] {
    let squared = v[0] * v[0] + v[1] * v[1];
    if squared > limit * limit {
        let scale = limit / exact_game_math::sqrt(squared);
        v.map(|x| x * scale)
    } else {
        v
    }
}
pub(crate) fn relative(a: &Body, b: &Body, [ra, rb]: [V; 2]) -> V {
    (b.v + b.spin.cross(rb)) - (a.v + a.spin.cross(ra))
}
pub(crate) fn effective(a: &Body, b: &Body, [ra, rb]: [V; 2], m: V, n: V) -> f32 {
    (a.mass.inv_mass + b.mass.inv_mass) * m.dot(n)
        + ra.cross(m).dot(mul_vec(a.inertia, ra.cross(n)))
        + rb.cross(m).dot(mul_vec(b.inertia, rb.cross(n)))
}

/// Apply the linear impulse `p` and the angular responses `w` to the two bodies.
#[inline]
fn push(a: &mut Body, z: &mut Body, p: V, w: [V; 2]) {
    a.v -= p * a.mass.inv_mass;
    z.v += p * z.mass.inv_mass;
    a.spin -= w[0];
    z.spin += w[1];
}
#[derive(Clone, Copy, Default)]
pub(crate) struct Point {
    /// The arms, and each body's inverse inertia applied to its arm crossed with the
    /// normal and with each tangent (tangent-major): the Jacobian and the angular
    /// responses, held with the masses.
    arms: [V; 2],
    wn: [V; 2],
    wt: [[V; 2]; 2],
    kn: f32,
    kt: [f32; 3],
    gap: f32,
    approach: f32,
    responded: bool,
}
#[derive(Clone, Copy, Default)]
pub(crate) struct Row {
    pub ids: [usize; 2],
    pub key: ManifoldKey,
    pub bucket: i32,
    pub joint: Option<Entity>,
    pub locator: usize,
    pub anchors: [[V; 4]; 2],
    pub n: V,
    pub mu: f32,
    pub restitution: f32,
    pub rest: f32,
    pub coeff: Option<SoftCoeffs>,
    pub j: [f32; 4],
    pub t: [[f32; 2]; 4],
    pub swept: bool,
    pub count: usize,
    pub(crate) basis: [V; 2],
    pub(crate) order: [usize; 4],
    pub(crate) coupling: [f32; 2],
    pub(crate) points: [Point; 4],
}
impl Row {
    pub fn width(&self) -> u64 {
        self.count as u64 * if self.joint.is_some() { 1 } else { 3 }
    }
    pub(super) fn prepare(&mut self) {
        self.order = [0, 1, 2, 3];
        if self.count >= 3 {
            let d = |k: usize| (self.anchors[0][k] - self.anchors[0][0]).length_squared();
            let opposite = (1..self.count)
                .max_by(|&i, &j| d(i).total_cmp(&d(j)))
                .unwrap();
            self.order.swap(1, opposite);
        }
    }
    /// Recompute gaps from the current poses. A contact row's arms, responses,
    /// effective masses and block inverses are computed at the start of the step and
    /// held through its substeps, so a pass only multiplies and adds; a joint's
    /// direction moves with its bodies, so its terms follow every refresh.
    pub(super) fn refresh(&mut self, b: &[Body]) {
        self.place(b, true)
    }
    pub(super) fn relax_refresh(&mut self, b: &[Body]) {
        self.place(b, self.joint.is_some())
    }
    fn place(&mut self, b: &[Body], masses: bool) {
        let [a, z] = self.ids.map(|i| &b[i]);
        if !masses && self.joint.is_none() {
            // A held contact's depths: each anchor against the normal turned into
            // its root's frame, so a point costs two dot products.
            let low = unrotate(a.rot, self.n);
            let high = unrotate(z.rot, self.n);
            let base = (z.p - a.p).dot(self.n);
            for i in 0..self.count {
                let [la, lb] = [self.anchors[0][i], self.anchors[1][i]];
                self.points[i].gap = base + lb.dot(high) - la.dot(low) - self.rest;
            }
            return;
        }
        for i in 0..self.count {
            let arms = [
                a.rot.rotate(self.anchors[0][i]),
                z.rot.rotate(self.anchors[1][i]),
            ];
            let sep = (z.p - a.p) + (arms[1] - arms[0]);
            if self.joint.is_some() {
                self.n = if sep == V::ZERO {
                    V::X
                } else {
                    sep.normalize_or_zero()
                };
            }
            let p = &mut self.points[i];
            p.gap = sep.dot(self.n) - self.rest;
            if !masses {
                continue;
            }
            p.arms = arms;
            let inverse = a.mass.inv_mass + z.mass.inv_mass;
            let cross = |d: V| arms.map(|r| r.cross(d));
            let respond = |r: [V; 2]| [mul_vec(a.inertia, r[0]), mul_vec(z.inertia, r[1])];
            let mass = |m: V, rm: [V; 2], n: V, w: [V; 2]| {
                inverse * m.dot(n) + rm[0].dot(w[0]) + rm[1].dot(w[1])
            };
            let rn = cross(self.n);
            p.wn = respond(rn);
            p.kn = mass(self.n, rn, self.n, p.wn);
            if self.mu > 0. {
                let [t, u] = self.basis;
                let (rt, ru) = (cross(t), cross(u));
                p.wt = [respond(rt), respond(ru)];
                p.kt = [
                    mass(t, rt, t, p.wt[0]),
                    mass(t, rt, u, p.wt[1]),
                    mass(u, ru, u, p.wt[1]),
                ];
            }
        }
        if !masses {
            return;
        }
        for i in 0..self.count / 2 {
            let [p, q] = [self.order[i * 2], self.order[i * 2 + 1]].map(|j| self.points[j]);
            let n = self.n;
            let cross = a.mass.inv_mass
                + z.mass.inv_mass
                + p.arms[0].cross(n).dot(q.wn[0])
                + p.arms[1].cross(n).dot(q.wn[1]);
            self.coupling[i] = cross;
        }
    }
    #[inline]
    fn apply(&self, a: &mut Body, z: &mut Body, i: usize, p: V) {
        a.v -= p * a.mass.inv_mass;
        z.v += p * z.mass.inv_mass;
        a.spin -= mul_vec(a.inertia, self.points[i].arms[0].cross(p));
        z.spin += mul_vec(z.inertia, self.points[i].arms[1].cross(p));
    }
    pub(super) fn capture(&mut self, b: &[Body], h: f32) {
        let [a, z] = self.ids.map(|i| &b[i]);
        for p in &mut self.points[..self.count] {
            let v = relative(a, z, p.arms).dot(self.n);
            if p.gap > 0. && v < 0. && p.approach == f32::INFINITY {
                p.approach = 0.;
                p.responded = false;
            }
            if p.gap <= (-v * h).max(0.) && p.approach != f32::INFINITY {
                p.approach = p.approach.min(v)
            }
        }
    }
    pub(super) fn warm(&mut self, b: &mut [Body]) {
        let [a, z] = b.get_disjoint_mut(self.ids).expect("distinct endpoints");
        for start in (0..self.count).step_by(2) {
            let mut sum = V::ZERO;
            let mut moment = [V::ZERO; 2];
            for &i in &self.order[start..(start + 2).min(self.count)] {
                if self.joint.is_none() && self.points[i].gap > 0. {
                    self.t[i] = [0.; 2];
                    if self.swept {
                        self.j[i] = 0.;
                    }
                }
                let [t, u] = self.basis;
                let ([jt, ju], jn) = (self.t[i], self.j[i]);
                sum += self.n * jn + t * jt + u * ju;
                let p = &self.points[i];
                for (k, m) in moment.iter_mut().enumerate() {
                    *m += p.wn[k] * jn + p.wt[0][k] * jt + p.wt[1][k] * ju;
                }
            }
            push(a, z, sum, moment);
        }
    }
    #[inline(never)]
    pub(super) fn solve<const RELAX: bool>(
        &mut self,
        b: &mut [Body],
        c: PhysicsConfig,
        h: f32,
    ) -> u64 {
        let mut visits = 0;
        let joint = self.joint.is_some();
        let s = self.coeff.unwrap_or(SoftCoeffs::HARD);
        if RELAX && joint && s.bias_rate > 0. {
            return 0;
        }
        let [a, z] = b.get_disjoint_mut(self.ids).expect("distinct endpoints");
        for start in (0..self.count).step_by(2) {
            let i = self.order[start];
            let j = self.order[(start + 1).min(self.count - 1)];

            let cross = if i == j { 0. } else { self.coupling[start / 2] };
            // Speed, mass scale, impulse scale and bias of one point (D2 row evaluation).
            let soft = |i: usize| {
                let p = &self.points[i];
                let vn = relative(a, z, p.arms).dot(self.n);
                if RELAX {
                    return (vn, 1., 0., 0.);
                }
                if !joint && p.gap > 0. {
                    return (vn, 1., 0., p.gap / h);
                }
                let cap = c.max_push_out_speed;
                if joint {
                    let rate = if s.bias_rate > 0. {
                        s.bias_rate
                    } else {
                        h.recip()
                    };
                    return (
                        vn,
                        s.mass_scale,
                        s.impulse_scale,
                        clamp_ordered(p.gap * rate, -cap, cap),
                    );
                }
                let bias = (s.bias_rate * (p.gap + c.slop).min(0.)).max(-cap);
                (vn, s.mass_scale, s.impulse_scale, bias)
            };
            // Each point's speed is read once, for its block right side or its single row.
            let si = soft(i);
            let sj = if i == j { si } else { soft(j) };
            let rhs = |i: usize, j: usize, (vn, mass, decay, bias): (f32, f32, f32, f32)| {
                let seed = self.points[i].kn * self.j[i] + cross * self.j[j];
                seed - mass * (vn + bias) - decay * seed
            };
            let lower = if joint { f32::NEG_INFINITY } else { 0. };
            // A single row takes the specified binary32 operation order.
            let single = |i: usize, (vn, mass, decay, bias): (f32, f32, f32, f32)| {
                let (k, old) = (self.points[i].kn, self.j[i]);
                (old + (((-mass * (vn + bias)) / k) - (decay * old))).max(lower)
            };
            let enabled = |i: usize| {
                self.points[i].kn > 0.
                    && (joint || self.points[i].gap <= 0. || !RELAX && !self.swept)
            };
            let (x, y) = (rhs(i, j, si), rhs(j, i, sj));
            let (aa, bb) = (self.points[i].kn, self.points[j].kn);
            let det = aa * bb - cross * cross;
            let on = [enabled(i), i != j && enabled(j)];
            visits += u64::from(on[0]) + u64::from(on[1]);
            let [u, v] = if on == [true, true] && det > 1e-6 * aa * bb {
                let (u, v) = ((bb * x - cross * y) / det, (aa * y - cross * x) / det);
                if u >= 0. && v >= 0. {
                    [u, v]
                } else if cross * (x / aa).max(0.) >= y {
                    [(x / aa).max(0.), 0.]
                } else {
                    [0., (y / bb).max(0.)]
                }
            } else if on == [true, false] {
                [single(i, si), self.j[j]]
            } else if on == [false, true] {
                [self.j[i], single(j, sj)]
            } else {
                let u = if on[0] {
                    ((x - cross * self.j[j]) / aa).max(lower)
                } else {
                    self.j[i]
                };
                let v = if on[1] {
                    ((y - cross * u) / bb).max(lower)
                } else {
                    self.j[j]
                };
                [u, v]
            };
            let du = u - self.j[i];
            let dv = if i != j { v - self.j[j] } else { 0. };
            self.j[i] = u;
            self.points[i].responded |= du > 0.;
            if i != j {
                self.j[j] = v;
                self.points[j].responded |= dv > 0.;
            }
            let (p, q) = (&self.points[i], &self.points[j]);
            let w = |k: usize| p.wn[k] * du + q.wn[k] * dv;
            push(a, z, self.n * (du + dv), [w(0), w(1)]);
        }
        for i in 0..self.count {
            let p = self.points[i];
            let gap = p.gap;
            if joint || gap > 0. || self.mu == 0. {
                continue;
            }

            let [t, u] = self.basis;
            visits += 2;
            let v = relative(a, z, p.arms);
            let [xx, xy, yy] = p.kt;
            let (x, y) = solve_2x2_friction(xx, xy, yy, -v.dot(t), -v.dot(u));
            let old = self.t[i];
            let mut candidate = [old[0] + x, old[1] + y];
            if xx * yy - xy * xy <= 1e-6 * xx * yy {
                candidate[usize::from(xx >= yy)] = 0.;
            }
            self.t[i] = disk(candidate, self.mu * self.j[i]);
            let [dt, du] = [0, 1].map(|k| self.t[i][k] - old[k]);
            let w = |k: usize| p.wt[0][k] * dt + p.wt[1][k] * du;
            push(a, z, t * dt + u * du, [w(0), w(1)]);
        }
        visits
    }
    pub(super) fn bounce(&mut self, b: &mut [Body], c: PhysicsConfig) {
        if self.joint.is_some() {
            return;
        }
        let [a, z] = b.get_disjoint_mut(self.ids).expect("distinct endpoints");
        for i in 0..self.count {
            let p = self.points[i];
            if !p.responded || p.approach >= -c.restitution_threshold || p.kn <= 0. {
                continue;
            }

            let scale = a.p.length().max(z.p.length()).max(1.);
            if p.gap > scale.next_up() - scale {
                continue;
            }
            let v = relative(a, z, p.arms).dot(self.n);
            self.apply(
                a,
                z,
                i,
                self.n * ((-self.restitution * p.approach - v) / p.kn).max(0.),
            );
            self.points[i].approach = f32::INFINITY;
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/held.rs"]
mod held_tests;
