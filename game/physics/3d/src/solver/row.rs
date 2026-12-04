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
#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(crate) fn rel_vel(va: V, sa: V, vz: V, sz: V, [ra, rb]: [V; 2]) -> V {
    (vz + sz.cross(rb)) - (va + sa.cross(ra))
}
#[inline]
pub(crate) fn relative(a: &Body, b: &Body, arms: [V; 2]) -> V {
    rel_vel(a.v, a.spin, b.v, b.spin, arms)
}
/// Update restitution capture state for one contact point; returns whether it
/// may bounce (`approach < -threshold`).
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn capture_point(
    vn: f32,
    raw: f32,
    swept_rest: bool,
    h: f32,
    threshold: f32,
    closing_gap: &mut bool,
    approach: &mut f32,
    responded: &mut bool,
) -> bool {
    *closing_gap = swept_rest && raw > 0. && vn < -threshold;
    if raw > 0. && vn < 0. && *approach == f32::INFINITY {
        *approach = 0.;
        *responded = false;
    }
    if raw <= (-vn * h).max(0.) && *approach != f32::INFINITY {
        *approach = approach.min(vn);
    }
    *approach < -threshold
}
/// Apply one restitution bounce impulse to body velocities `(va, vz)`, using mass/inertia
/// from `(ba, bz)`. Returns `false` if the point's gap exceeded the resting tolerance.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn bounce_point(
    ba: &Body,
    bz: &Body,
    va: &mut BodyVel,
    vz: &mut BodyVel,
    arms: [V; 2],
    n: V,
    rest: f32,
    approach: f32,
    kn: f32,
    gap: f32,
) -> bool {
    let scale = ba.p.length().max(bz.p.length()).max(1.);
    if gap > scale.next_up() - scale {
        return false;
    }
    let v = rel_vel(va.v, va.spin, vz.v, vz.spin, arms).dot(n);
    let imp = n * ((-rest * approach - v) / kn).max(0.);
    va.v -= imp * ba.mass.inv_mass;
    vz.v += imp * bz.mass.inv_mass;
    va.spin -= mul_vec(ba.inertia, arms[0].cross(imp));
    vz.spin += mul_vec(bz.inertia, arms[1].cross(imp));
    true
}
pub(crate) fn effective(a: &Body, b: &Body, [ra, rb]: [V; 2], m: V, n: V) -> f32 {
    (a.mass.inv_mass + b.mass.inv_mass) * m.dot(n)
        + ra.cross(m).dot(mul_vec(a.inertia, ra.cross(n)))
        + rb.cross(m).dot(mul_vec(b.inertia, rb.cross(n)))
}

#[derive(Clone, Copy, Default)]
pub(crate) struct BodyVel {
    pub v: V,
    pub spin: V,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct BodyPose {
    pub p: V,
    pub rot: Quat,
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
    pub(super) arms: [V; 2],
    pub(super) wn: [V; 2],
    pub(super) wt: [[V; 2]; 2],
    pub(super) kn: f32,
    pub(super) kt: [f32; 3],
    pub(super) gap: f32,
    pub(super) closing_gap: bool,
    pub(super) approach: f32,
    pub(super) responded: bool,
}
/// Prepared per-point Jacobians and effective masses for a [`Row`]. Kept
/// outside `Row` so lane-packed contacts build it on the stack and never write
/// it to heap memory.
#[derive(Clone, Copy, Default)]
pub(crate) struct RowPoints {
    pub(crate) support_slop: f32,
    pub(crate) order: [u8; 4],
    pub(crate) coupling: [f32; 2],
    pub(crate) points: [Point; 4],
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
    pub depth: f32,
    pub thin: bool,
    pub restitution: f32,
    pub rest: f32,
    pub coeff: Option<SoftCoeffs>,
    pub j: [f32; 4],
    pub t: [[f32; 2]; 4],
    pub swept: bool,
    pub count: usize,
    pub(crate) basis: [V; 2],
}
impl Row {
    /// A solved support can transmit the normal impulse of a simultaneous hold.
    pub(crate) fn bears_load(&self, rp: &RowPoints) -> bool {
        self.swept
            && self.joint.is_none()
            && (0..self.count).any(|i| self.j[i] > 0. && rp.points[i].gap <= self.depth)
    }
    pub fn width(&self) -> u64 {
        self.count as u64 * if self.joint.is_some() { 1 } else { 3 }
    }
    pub(super) fn order(&self) -> [u8; 4] {
        let mut order = [0, 1, 2, 3];
        if self.count >= 3 {
            let d = |k: usize| (self.anchors[0][k] - self.anchors[0][0]).length_squared();
            let opposite = (1..self.count)
                .max_by(|&i, &j| d(i).total_cmp(&d(j)))
                .unwrap();
            order.swap(1, opposite);
        }
        order
    }
    pub(super) fn prepare(&self, rp: &mut RowPoints) {
        rp.order = self.order();
    }
    /// Recompute gaps from the current poses. A contact row's arms, responses,
    /// effective masses and block inverses are computed at the start of the step and
    /// held through its substeps, so a pass only multiplies and adds; a joint's
    /// direction moves with its bodies, so its terms follow every refresh.
    ///
    /// A swept pair has no speculative row. One within the slop when the
    /// step's rows are prepared is touching for the step: a point of its
    /// manifold within the slop is at depth zero, so the pair rests on its
    /// manifold and its friction as an unswept pair does. A point beyond the
    /// slop, and a pair that arrives within it during the step, is open: the
    /// sweep answers it.
    pub(super) fn refresh(&mut self, rp: &mut RowPoints, b: &[Body], slop: f32) {
        self.locate(rp, b, true);
        let near = rp.points[..self.count].iter().any(|p| p.gap <= slop);
        rp.support_slop = if self.swept && self.joint.is_none() && near {
            slop
        } else if self.thin {
            f32::EPSILON
        } else {
            0.
        };
    }
    pub(super) fn relax_refresh(&mut self, rp: &mut RowPoints, b: &[Body]) {
        self.locate(rp, b, self.joint.is_some());
    }
    pub(super) fn support_gap(rp: &RowPoints, i: usize) -> f32 {
        let p = &rp.points[i];
        if !p.closing_gap && p.gap > 0. && p.gap <= rp.support_slop {
            0.
        } else {
            p.gap
        }
    }
    fn locate(&mut self, rp: &mut RowPoints, b: &[Body], masses: bool) {
        let [a, z] = self.ids.map(|i| &b[i]);
        if !masses && self.joint.is_none() {
            // A held contact's depths: each anchor against the normal turned into
            // its root's frame, so a point costs two dot products.
            let low = unrotate(a.rot, self.n);
            let high = unrotate(z.rot, self.n);
            let base = (z.p - a.p).dot(self.n);
            for i in 0..self.count {
                let [la, lb] = [self.anchors[0][i], self.anchors[1][i]];
                rp.points[i].gap = base + lb.dot(high) - la.dot(low) - self.rest;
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
            let p = &mut rp.points[i];
            p.gap = sep.dot(self.n) - self.rest;
            if !masses {
                continue;
            }
            p.closing_gap = false;
            p.approach = 0.;
            p.responded = false;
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
                // A thin contact has a hard normal. Use a scalar upper bound on
                // tangent effective inverse mass so projection onto the friction
                // disk opposes slip even when the two arms are anisotropic.
                if self.thin {
                    let [xx, xy, yy] = p.kt;
                    let k = xx.max(yy) + xy.abs();
                    p.kt = [k, 0., k];
                }
            } else {
                p.wt = [[V::ZERO; 2]; 2];
                p.kt = [0.; 3];
            }
        }
        if !masses {
            return;
        }
        for i in self.count..4 {
            rp.points[i] = Point::default();
        }
        rp.coupling = [0.; 2];
        for i in 0..self.count / 2 {
            let [p, q] =
                [rp.order[i * 2] as usize, rp.order[i * 2 + 1] as usize].map(|j| rp.points[j]);
            let n = self.n;
            let cross = a.mass.inv_mass
                + z.mass.inv_mass
                + p.arms[0].cross(n).dot(q.wn[0])
                + p.arms[1].cross(n).dot(q.wn[1]);
            rp.coupling[i] = cross;
        }
    }
    pub(super) fn capture(&self, rp: &mut RowPoints, b: &[Body], h: f32, threshold: f32) {
        let [a, z] = self.ids.map(|i| &b[i]);
        let swept_rest = self.swept && self.restitution > 0.;
        for p in &mut rp.points[..self.count] {
            let v = relative(a, z, p.arms).dot(self.n);
            capture_point(
                v,
                p.gap,
                swept_rest,
                h,
                threshold,
                &mut p.closing_gap,
                &mut p.approach,
                &mut p.responded,
            );
        }
    }
    pub(super) fn warm(&mut self, rp: &RowPoints, b: &mut [Body]) {
        let [a, z] = b.get_disjoint_mut(self.ids).expect("distinct endpoints");
        for start in (0..self.count).step_by(2) {
            let mut sum = V::ZERO;
            let mut moment = [V::ZERO; 2];
            for &ord in &rp.order[start..(start + 2).min(self.count)] {
                let i = ord as usize;
                if self.joint.is_none() && Self::support_gap(rp, i) > 0. {
                    self.t[i] = [0.; 2];
                    if self.swept {
                        self.j[i] = 0.;
                    }
                }
                let [t, u] = self.basis;
                let ([jt, ju], jn) = (self.t[i], self.j[i]);
                sum += self.n * jn + t * jt + u * ju;
                let p = &rp.points[i];
                for (k, m) in moment.iter_mut().enumerate() {
                    *m += p.wn[k] * jn + p.wt[0][k] * jt + p.wt[1][k] * ju;
                }
            }
            push(a, z, sum, moment);
        }
    }
    #[inline(never)]
    pub(super) fn solve_inner(
        &mut self,
        rp: &mut RowPoints,
        b: &mut [Body],
        c: PhysicsConfig,
        h: f32,
        relax: bool,
    ) -> u64 {
        let mut visits = 0;
        let joint = self.joint.is_some();
        let s = self.coeff.unwrap_or(SoftCoeffs::HARD);
        if relax && joint && s.bias_rate > 0. {
            return 0;
        }
        let [a, z] = b.get_disjoint_mut(self.ids).expect("distinct endpoints");
        for start in (0..self.count).step_by(2) {
            let i = rp.order[start] as usize;
            let j = rp.order[(start + 1).min(self.count - 1)] as usize;

            let cross = if i == j { 0. } else { rp.coupling[start / 2] };
            // Speed, mass scale, impulse scale and bias of one point (D2 row evaluation).
            let soft = |i: usize, held: f32| {
                let p = &rp.points[i];
                let vn = relative(a, z, p.arms).dot(self.n);
                if relax {
                    return (vn, 1., 0., 0.);
                }
                let gap = Self::support_gap(rp, i);
                if !joint && gap > 0. {
                    return (vn, 1., 0., gap / h);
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
                let raw = s.bias_rate * (p.gap + self.depth).min(0.);
                let bias = math::contact_bias(
                    raw,
                    cap,
                    held,
                    s.mass_scale,
                    s.impulse_scale,
                    vn,
                    (c.restitution_threshold, self.swept),
                );
                (vn, s.mass_scale, s.impulse_scale, bias)
            };
            // Each point's speed is read once, for its block right side or its single row.
            let enabled = |i: usize| {
                rp.points[i].kn > 0.
                    && (joint || Self::support_gap(rp, i) <= 0. || !relax && !self.swept)
            };
            let on = [enabled(i), i != j && enabled(j)];
            let seed = |i: usize, j: usize| {
                let single = rp.points[i].kn * self.j[i];
                if on == [true, true] {
                    single + cross * self.j[j]
                } else {
                    single
                }
            };
            let (seed_i, seed_j) = (seed(i, j), seed(j, i));
            let si = soft(i, seed_i);
            let sj = if i == j { si } else { soft(j, seed_j) };
            let rhs = |seed: f32, (vn, mass, decay, bias): (f32, f32, f32, f32)| {
                seed - mass * (vn + bias) - decay * seed
            };
            let lower = if joint { f32::NEG_INFINITY } else { 0. };
            // A single row takes the specified binary32 operation order.
            let single = |i: usize, (vn, mass, decay, bias): (f32, f32, f32, f32)| {
                let (k, old) = (rp.points[i].kn, self.j[i]);
                (old + (((-mass * (vn + bias)) / k) - (decay * old))).max(lower)
            };
            let (x, y) = (rhs(seed_i, si), rhs(seed_j, sj));
            let (aa, bb) = (rp.points[i].kn, rp.points[j].kn);
            let det = aa * bb - cross * cross;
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
            rp.points[i].responded |= du > 0.;
            if i != j {
                self.j[j] = v;
                rp.points[j].responded |= dv > 0.;
            }
            let (p, q) = (&rp.points[i], &rp.points[j]);
            let w = |k: usize| p.wn[k] * du + q.wn[k] * dv;
            push(a, z, self.n * (du + dv), [w(0), w(1)]);
        }
        for i in 0..self.count {
            let p = rp.points[i];
            let gap = Self::support_gap(rp, i);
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
    pub(super) fn bounce(&self, rp: &mut RowPoints, b: &mut [Body], c: PhysicsConfig) {
        if self.joint.is_some() {
            return;
        }
        let [a, z] = b.get_disjoint_mut(self.ids).expect("distinct endpoints");
        let mut va = BodyVel {
            v: a.v,
            spin: a.spin,
        };
        let mut vz = BodyVel {
            v: z.v,
            spin: z.spin,
        };
        for i in 0..self.count {
            let p = rp.points[i];
            if !p.responded || p.approach >= -c.restitution_threshold || p.kn <= 0. {
                continue;
            }
            if bounce_point(
                a,
                z,
                &mut va,
                &mut vz,
                p.arms,
                self.n,
                self.restitution,
                p.approach,
                p.kn,
                p.gap,
            ) {
                rp.points[i].approach = f32::INFINITY;
            }
        }
        (a.v, a.spin) = (va.v, va.spin);
        (z.v, z.spin) = (vz.v, vz.spin);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/held.rs"]
mod held_tests;

/// A contact's rolling resistance (LLP 1188 D2), kept beside its row only in a
/// world that registers the column: the arm, and the angular impulse it holds
/// this substep.
#[derive(Clone, Copy, Default)]
pub(crate) struct Roll {
    pub arm: f32,
    pub(crate) spent: V,
}
impl Roll {
    /// Opposes the bodies' relative spin across the contact normal. The
    /// angular impulse held this substep stays within the arm times the normal
    /// impulse the row holds now, so a pass that unloads the row takes back
    /// what the row no longer bears.
    pub(super) fn resist(&mut self, row: &Row, b: &mut [Body]) {
        let [a, z] = b.get_disjoint_mut(row.ids).expect("distinct endpoints");
        let n = row.n;
        let spin = z.spin - a.spin;
        // The spin across `n`; it vanishes for spin along `n` whatever `n`'s
        // length.
        let rolling = n.cross(spin).cross(n) / n.dot(n);
        let speed = exact_game_math::sqrt(rolling.dot(rolling));
        let mut held = self.spent;
        if speed > 0. {
            let axis = rolling / speed;
            let k = mul_vec(a.inertia, axis).dot(axis) + mul_vec(z.inertia, axis).dot(axis);
            if k > 0. {
                held += axis * (speed / k);
            }
        }
        let bound = self.arm * row.j[..row.count].iter().sum::<f32>();
        let length = exact_game_math::sqrt(held.dot(held));
        if length > bound {
            held = if bound > 0. {
                held * (bound / length)
            } else {
                V::ZERO
            };
        }
        let change = held - self.spent;
        self.spent = held;
        a.spin += mul_vec(a.inertia, change);
        z.spin -= mul_vec(z.inertia, change);
    }
}
