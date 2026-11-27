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

#[derive(Clone, Copy, Default)]
pub(crate) struct Point {
    arms: [V; 2],
    kn: f32,
    kt: [f32; 3],
    gap: f32,
    approach: f32,
    responded: bool,
}
#[derive(Default)]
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
    pub(super) fn refresh(&mut self, b: &[Body]) {
        let [a, z] = self.ids.map(|i| &b[i]);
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
            let [t, u] = self.basis;
            let p = &mut self.points[i];
            p.arms = arms;
            p.gap = sep.dot(self.n) - self.rest;
            p.kn = effective(a, z, arms, self.n, self.n);
            if self.mu > 0. {
                p.kt = [
                    effective(a, z, arms, t, t),
                    effective(a, z, arms, t, u),
                    effective(a, z, arms, u, u),
                ]
            }
        }
        for i in 0..self.count / 2 {
            let [p, q] = [self.order[i * 2], self.order[i * 2 + 1]].map(|j| self.points[j].arms);
            self.coupling[i] = a.mass.inv_mass
                + z.mass.inv_mass
                + p[0]
                    .cross(self.n)
                    .dot(mul_vec(a.inertia, q[0].cross(self.n)))
                + p[1]
                    .cross(self.n)
                    .dot(mul_vec(z.inertia, q[1].cross(self.n)));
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
                let impulse = self.n * self.j[i] + t * self.t[i][0] + u * self.t[i][1];
                sum += impulse;
                for (k, m) in moment.iter_mut().enumerate() {
                    *m += self.points[i].arms[k].cross(impulse)
                }
            }
            a.v -= sum * a.mass.inv_mass;
            z.v += sum * z.mass.inv_mass;
            a.spin -= mul_vec(a.inertia, moment[0]);
            z.spin += mul_vec(z.inertia, moment[1]);
        }
    }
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
                let p = self.points[i];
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
                        (p.gap * rate).clamp(-cap, cap),
                    );
                }
                let bias = (s.bias_rate * (p.gap + c.slop).min(0.)).max(-cap);
                (vn, s.mass_scale, s.impulse_scale, bias)
            };
            let rhs = |i: usize, j: usize| {
                let seed = self.points[i].kn * self.j[i] + cross * self.j[j];
                let (vn, mass, decay, bias) = soft(i);
                seed - mass * (vn + bias) - decay * seed
            };
            let lower = if joint { f32::NEG_INFINITY } else { 0. };
            // A single row takes the specified binary32 operation order.
            let single = |i: usize| {
                let (vn, mass, decay, bias) = soft(i);
                let (k, old) = (self.points[i].kn, self.j[i]);
                (old + (((-mass * (vn + bias)) / k) - (decay * old))).max(lower)
            };
            let enabled = |i: usize| {
                self.points[i].kn > 0.
                    && (joint || self.points[i].gap <= 0. || !RELAX && !self.swept)
            };
            let (x, y) = (rhs(i, j), rhs(j, i));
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
                [single(i), self.j[j]]
            } else if on == [false, true] {
                [self.j[i], single(j)]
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
            let impulse = self.n * (du + dv);
            a.v -= impulse * a.mass.inv_mass;
            z.v += impulse * z.mass.inv_mass;
            let arm = |k: usize| self.points[i].arms[k] * du + self.points[j].arms[k] * dv;
            a.spin -= mul_vec(a.inertia, arm(0).cross(self.n));
            z.spin += mul_vec(z.inertia, arm(1).cross(self.n));
        }
        for i in 0..self.count {
            let p = self.points[i];
            let gap = p.gap;
            if joint || gap > 0. || self.mu == 0. {
                continue;
            }

            let v = relative(a, z, p.arms);
            let [t, u] = self.basis;
            let [xx, xy, yy] = p.kt;
            visits += 2;
            let (x, y) = solve_2x2_friction(xx, xy, yy, -v.dot(t), -v.dot(u));
            let old = self.t[i];
            let mut candidate = [old[0] + x, old[1] + y];
            if xx * yy - xy * xy <= 1e-6 * xx * yy {
                candidate[usize::from(xx >= yy)] = 0.;
            }
            self.t[i] = disk(candidate, self.mu * self.j[i]);
            self.apply(
                a,
                z,
                i,
                t * (self.t[i][0] - old[0]) + u * (self.t[i][1] - old[1]),
            );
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
