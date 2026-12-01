use super::*;
use lanes::BodyVel;

// Each coordinate holds the two points along one manifold axis.
#[derive(Default, Clone, Copy)]
pub(crate) struct Axis {
    pub arm: [V; 2],
    pub diag: V,
    pub(super) off: f32,
}
impl Axis {
    pub fn new(arm: [V; 2], a: &Body, b: &Body) -> Self {
        let [x, y] = arm;
        let mass = a.mass.inv_mass + b.mass.inv_mass;
        let (u, v) = (x * a.mass.inv_inertia, y * b.mass.inv_inertia);
        Self {
            arm,
            diag: V::splat(mass) + x * u + y * v,
            off: mass + x.x * u.y + y.x * v.y,
        }
    }
    pub fn speed(&self, a: &Body, b: &Body, n: V) -> V {
        V::splat((b.v - a.v).dot(n)) + self.arm[1] * b.spin - self.arm[0] * a.spin
    }
    pub(super) fn product(&self, j: V) -> V {
        self.diag * j + V::new(j.y, j.x) * self.off
    }
    pub(super) fn normal(&self, rhs: V, old: V, enabled: [bool; 2], joint: bool) -> V {
        let (xx, xy, yy) = (self.diag.x, self.off, self.diag.y);
        let det = xx * yy - xy * xy;
        if enabled == [true, true] && det > 1e-6 * xx * yy {
            let both = V::new(yy * rhs.x - xy * rhs.y, xx * rhs.y - xy * rhs.x) / det;
            if both.x >= 0. && both.y >= 0. {
                return both;
            }
            let one = V::new((rhs.x / xx).max(0.), (rhs.y / yy).max(0.));
            if xy * one.x >= rhs.y {
                return V::new(one.x, 0.);
            }
            if xy * one.y >= rhs.x {
                return V::new(0., one.y);
            }
            return V::ZERO;
        }
        let lower = if joint { f32::NEG_INFINITY } else { 0. };
        let next = |on: bool, old: f32, r: f32, k: f32| {
            if !on || k == 0. {
                return old;
            }
            (r / k).max(lower)
        };
        let x = next(enabled[0], old.x, rhs.x - xy * old.y, xx);
        V::new(x, next(enabled[1], old.y, rhs.y - xy * x, yy))
    }
}
#[derive(Default, Clone, Copy)]
pub(crate) struct Row {
    pub ids: [usize; 2],
    pub key: ManifoldKey,
    pub bucket: i32,
    pub joint: Option<Entity>,
    pub locator: usize,
    pub anchors: [[V; 2]; 2],
    pub disc_radius: [f32; 2],
    pub n: V,
    pub mu: f32,
    pub depth: f32,
    pub restitution: f32,
    pub rest: f32,
    pub coeff: Option<SoftCoeffs>,
    pub j: V,
    pub t: V,
    pub swept: bool,
    /// A swept pair within the slop when the step's rows were prepared: it
    /// rests on this manifold for the step.
    pub touching: bool,
    pub count: usize,
    pub normal: Axis,
    pub tangent: Axis,
    pub gap: V,
    pub geometric_gap: V,
    pub closing_gap: [bool; 2],
    pub approach: [f32; 2],
    pub responded: [bool; 2],
}
/// Shared geometry/mass refresh for one 2D contact row (used by both `Row` and `Pack`).
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn refresh_contact_axes(
    anchors: [[V; 2]; 2],
    disc_radius: [f32; 2],
    pa: V,
    rota: V,
    pz: V,
    rotz: V,
    n: V,
    t: V,
    im_sum: f32,
    iia: f32,
    iiz: f32,
    count: usize,
    swept: bool,
    thin: bool,
    slop: f32,
    start: bool,
    touching: &mut bool,
    closing_gap: [bool; 2],
) -> (V, V, Axis, Axis) {
    let mut ra = [rotate(rota, anchors[0][0]), rotate(rota, anchors[0][1])];
    let mut rz = [rotate(rotz, anchors[1][0]), rotate(rotz, anchors[1][1])];
    if disc_radius != [0.; 2] {
        let [first, second] = [n * disc_radius[0], n * disc_radius[1]];
        ra = [ra[0] + first, ra[1] + first];
        rz = [rz[0] - second, rz[1] - second];
    }
    let delta = pz - pa;
    let geom = V::new(
        (delta + (rz[0] - ra[0])).dot(n),
        (delta + (rz[1] - ra[1])).dot(n),
    );
    if start {
        let near = geom.x <= slop || (count > 1 && geom.y <= slop);
        *touching = swept && near;
    }
    let mut gap = geom;
    if *touching || thin {
        let s = if thin && !*touching {
            f32::EPSILON
        } else {
            slop
        };
        if !closing_gap[0] && gap.x > 0. && gap.x <= s {
            gap.x = 0.;
        }
        if !closing_gap[1] && gap.y > 0. && gap.y <= s {
            gap.y = 0.;
        }
    }
    let axis = |dir: V| {
        let x = V::new(cross(ra[0], dir), cross(ra[1], dir));
        let y = V::new(cross(rz[0], dir), cross(rz[1], dir));
        let (u, v) = (x * iia, y * iiz);
        Axis {
            arm: [x, y],
            diag: V::splat(im_sum) + x * u + y * v,
            off: im_sum + x.x * u.y + y.x * v.y,
        }
    };
    (gap, geom, axis(n), axis(t))
}

/// Update restitution capture state for one 2D contact point; returns whether it
/// may bounce (`approach < -threshold`).
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn capture_point_2d(
    vn: f32,
    gap: f32,
    swept_rest: bool,
    h: f32,
    threshold: f32,
    closing: &mut bool,
    approach: &mut f32,
    responded: &mut bool,
) -> bool {
    *closing = swept_rest && gap > 0. && vn < -threshold;
    if gap > 0. && vn < 0. && *approach == f32::INFINITY {
        *approach = 0.;
        *responded = false;
    }
    if gap <= (-vn * h).max(0.) && *approach != f32::INFINITY {
        *approach = approach.min(vn);
    }
    *approach < -threshold
}

/// Apply one 2D restitution bounce impulse; returns `false` if gap exceeded tolerance.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn bounce_point_2d(
    ba: &Body,
    bz: &Body,
    va: &mut BodyVel,
    vz: &mut BodyVel,
    n: V,
    arm: [f32; 2],
    k_diag: f32,
    rest: f32,
    approach: f32,
    geom_gap: f32,
) -> bool {
    let scale = ba.p.length().max(bz.p.length()).max(1.);
    if geom_gap > scale.next_up() - scale {
        return false;
    }
    let v = (vz.v - va.v).dot(n) + arm[1] * vz.spin - arm[0] * va.spin;
    if k_diag > 0. {
        let j = ((-rest * approach - v) / k_diag).max(0.);
        let imp = n * j;
        va.v += imp * (-ba.mass.inv_mass);
        vz.v += imp * bz.mass.inv_mass;
        va.spin += (-ba.mass.inv_inertia) * (arm[0] * j);
        vz.spin += bz.mass.inv_inertia * (arm[1] * j);
    }
    true
}

impl Row {
    /// A solved support can transmit the normal impulse of a simultaneous hold.
    pub(crate) fn bears_load(&self) -> bool {
        self.swept
            && self.joint.is_none()
            && (0..self.count)
                .any(|i| array(self.j)[i] > 0. && array(self.geometric_gap)[i] <= self.depth)
    }
    pub fn width(&self) -> u64 {
        self.count as u64 * (1 + u64::from(self.joint.is_none()))
    }
    pub(super) fn refresh(&mut self, b: &[Body], slop: f32, start: bool) {
        let [a, z] = self.ids.map(|i| &b[i]);
        if self.joint.is_none() {
            let thin = self.depth > 0. && self.depth < slop;
            let (gap, geom, normal, tangent) = refresh_contact_axes(
                self.anchors,
                self.disc_radius,
                a.p,
                a.rot,
                z.p,
                z.rot,
                self.n,
                tangent_2d(self.n),
                a.mass.inv_mass + z.mass.inv_mass,
                a.mass.inv_inertia,
                z.mass.inv_inertia,
                self.count,
                self.swept,
                thin,
                slop,
                start,
                &mut self.touching,
                self.closing_gap,
            );
            self.gap = gap;
            self.geometric_gap = geom;
            self.normal = normal;
            self.tangent = tangent;
            return;
        }
        let ra = self.anchors[0].map(|point| rotate(a.rot, point));
        let rz = self.anchors[1].map(|point| rotate(z.rot, point));
        let delta = z.p - a.p;
        let d = [delta + (rz[0] - ra[0]), delta + (rz[1] - ra[1])];
        self.n = if d[0] == V::ZERO {
            V::X
        } else {
            d[0].normalize_or_zero()
        };
        self.gap = V::new(d[0].dot(self.n), d[1].dot(self.n)) - V::splat(self.rest);
        self.geometric_gap = self.gap;
        let arms = |dir| [ra, rz].map(|[x, y]| V::new(cross(x, dir), cross(y, dir)));
        self.normal = Axis::new(arms(self.n), a, z);
        self.tangent = Axis::new(arms(tangent_2d(self.n)), a, z);
    }
    #[inline(always)]
    pub(super) fn apply(&self, b: &mut [Body], j: V, t: V) {
        let p = self.n * (j.x + j.y) + tangent_2d(self.n) * (t.x + t.y);
        for (i, sign) in [(0, -1.), (1, 1.)] {
            let b = &mut b[self.ids[i]];
            b.v += p * (sign * b.mass.inv_mass);
            b.spin += sign
                * b.mass.inv_inertia
                * (self.normal.arm[i].dot(j) + self.tangent.arm[i].dot(t));
        }
    }
    pub(super) fn capture(&mut self, b: &[Body], h: f32, threshold: f32) {
        let [a, z] = self.ids.map(|i| &b[i]);
        let vn = array(self.normal.speed(a, z, self.n));
        let swept_rest = self.swept && self.restitution > 0.;
        for (i, &v) in vn.iter().enumerate().take(self.count) {
            let gap = array(self.geometric_gap)[i];
            capture_point_2d(
                v,
                gap,
                swept_rest,
                h,
                threshold,
                &mut self.closing_gap[i],
                &mut self.approach[i],
                &mut self.responded[i],
            );
            if self.closing_gap[i] {
                if i == 0 {
                    self.gap.x = gap;
                } else {
                    self.gap.y = gap;
                }
            }
        }
    }
    pub(super) fn warm(&mut self, b: &mut [Body]) {
        if self.joint.is_none() {
            let mask = V::new(f32::from(self.gap.x <= 0.), f32::from(self.gap.y <= 0.));
            self.t = self.t * mask;
            if self.swept {
                self.j = self.j * mask;
            }
        }
        self.apply(b, self.j, self.t);
    }
    #[inline(never)]
    pub(super) fn solve_inner(&mut self, b: &mut [Body], c: PhysicsConfig, h: f32, relax: bool) {
        let joint = self.joint.is_some();
        let s = self.coeff.unwrap_or(SoftCoeffs::HARD);
        if joint && relax && s.bias_rate > 0. {
            return;
        }
        let [a, z] = self.ids.map(|i| &b[i]);
        let vn = self.normal.speed(a, z, self.n);
        let on = |gap| joint || gap <= 0. || !relax && !self.swept;
        let enabled = [on(self.gap.x), self.count == 2 && on(self.gap.y)];
        let seed = if enabled == [true, true] {
            self.normal.product(self.j)
        } else {
            self.normal.diag * self.j
        };
        // Mass scale, impulse scale and bias of one normal coordinate (D2 row evaluation).
        let soft = |gap: f32, held: f32, vn: f32| {
            if relax {
                return (1., 0., 0.);
            }
            if !joint && gap > 0. {
                return (1., 0., gap / h);
            }
            let cap = c.max_push_out_speed;
            if joint {
                let rate = if s.bias_rate > 0. {
                    s.bias_rate
                } else {
                    h.recip()
                };
                return (
                    s.mass_scale,
                    s.impulse_scale,
                    clamp_ordered(gap * rate, -cap, cap),
                );
            }
            let raw = s.bias_rate * (gap + self.depth).min(0.);
            let bias = math::contact_bias(
                raw,
                cap,
                held,
                s.mass_scale,
                s.impulse_scale,
                vn,
                (c.restitution_threshold, self.swept),
            );
            (s.mass_scale, s.impulse_scale, bias)
        };
        let scales = [
            soft(self.gap.x, seed.x, vn.x),
            soft(self.gap.y, seed.y, vn.y),
        ];
        let rhs = |(mass, decay, bias): (f32, f32, f32), seed: f32, v: f32| {
            seed - mass * (v + bias) - decay * seed
        };
        let j = if enabled[0] != enabled[1] {
            // A single row takes the specified binary32 operation order.
            let i = usize::from(enabled[1]);
            let at = |v: V| [v.x, v.y][i];
            let (k, (mass, decay, bias)) = (at(self.normal.diag), scales[i]);
            let (v, old) = (at(vn), at(self.j));
            let lower = if joint { f32::NEG_INFINITY } else { 0. };
            let mut j = [self.j.x, self.j.y];
            if k != 0. {
                j[i] = (old + (((-mass * (v + bias)) / k) - (decay * old))).max(lower);
            }
            V::new(j[0], j[1])
        } else {
            let rhs = V::new(rhs(scales[0], seed.x, vn.x), rhs(scales[1], seed.y, vn.y));
            self.normal.normal(rhs, self.j, enabled, joint)
        };
        if j == V::ZERO && self.j == V::ZERO && self.t == V::ZERO {
            return;
        }
        let dj = j - self.j;
        self.responded[0] |= dj.x > 0.;
        self.responded[1] |= dj.y > 0.;
        self.j = j;
        // Normal and tangent linear velocities are orthogonal. Only the angular response couples them.
        let wf = |i: usize, b: &Body| self.normal.arm[i].dot(dj) * b.mass.inv_inertia;
        let t = &self.tangent;
        let vt = t.speed(a, z, tangent_2d(self.n)) + t.arm[0] * wf(0, a) + t.arm[1] * wf(1, z);
        let friction = |gap: f32, k: f32, v: f32, old: f32, limit: f32| {
            if joint || gap > 0. || k <= 0. {
                old
            } else {
                clamp_ordered(old - v / k, -limit, limit)
            }
        };
        // A two-point face can carry part of its normal load on the
        // speculative corner. Its closed corner carries the face's dry
        // friction while the other corner is within the support slop.
        let mut limit = j * self.mu;
        if self.count == 2 && !joint && self.gap.x.max(self.gap.y) <= c.slop {
            if self.gap.x <= 0. && self.gap.y > 0. {
                limit.x += (limit.y - self.t.y.abs()).max(0.);
            }
            if self.gap.y <= 0. && self.gap.x > 0. {
                limit.y += (limit.x - self.t.x.abs()).max(0.);
            }
        }
        let x = friction(self.gap.x, t.diag.x, vt.x, self.t.x, limit.x);
        let v = vt.y + t.off * (x - self.t.x);
        let y = friction(self.gap.y, t.diag.y, v, self.t.y, limit.y);
        // With the second tangent fixed at its friction limit, solve
        // the first coordinate against that final impulse.
        let x = if y != self.t.y && self.count == 2 && y.abs() == limit.y {
            friction(
                self.gap.x,
                t.diag.x,
                vt.x + t.off * (y - self.t.y),
                self.t.x,
                limit.x,
            )
        } else {
            x
        };
        let jt = V::new(x, y);
        self.apply(b, dj, jt - self.t);
        self.t = jt;
    }
    pub(super) fn bounce(&mut self, b: &mut [Body], c: PhysicsConfig) {
        if self.joint.is_some() {
            return;
        }
        let [ia, iz] = self.ids;
        let [mut va, mut vz] = [ia, iz].map(|i| BodyVel {
            v: b[i].v,
            spin: b[i].spin,
        });
        for i in 0..self.count {
            if !self.responded[i] || self.approach[i] >= -c.restitution_threshold {
                continue;
            }
            let arm = [array(self.normal.arm[0])[i], array(self.normal.arm[1])[i]];
            let k = array(self.normal.diag)[i];
            if bounce_point_2d(
                &b[ia],
                &b[iz],
                &mut va,
                &mut vz,
                self.n,
                arm,
                k,
                self.restitution,
                self.approach[i],
                array(self.geometric_gap)[i],
            ) {
                self.approach[i] = f32::INFINITY;
            }
        }
        (b[ia].v, b[ia].spin) = (va.v, va.spin);
        (b[iz].v, b[iz].spin) = (vz.v, vz.spin);
    }
}
