use super::*;

pub(crate) type MapRow = (
    ManifoldKey,
    Option<ManifoldMeta2D>,
    ManifoldImpulse2D,
    Option<(ManifoldImpulse2D, u32)>,
    u32,
);
#[derive(Default)]
pub(crate) struct SolverScratch {
    pub bodies: Vec<Body>,
    pub gather_work: WorkCell,
    roots: Vec<usize>,
    minimum: Vec<u16>,
    pub previous: Vec<ManifoldKey>,
    pub observations: Vec<(Pair, bool)>,
    pub maps: Vec<MapRow>,
    pub deleted: Vec<(Entity, ManifoldKey)>,
    pub inserted: u64,
    pub rows: Vec<Row>,
    pub ccd: ccd::Drift,
}
pub(crate) type Sweep = (ManifoldKey, [usize; 2], f32);
// Each coordinate holds the two points along one manifold axis.
#[derive(Default, Clone, Copy)]
pub(crate) struct Axis {
    pub arm: [V; 2],
    pub diag: V,
    off: f32,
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
    fn product(&self, j: V) -> V {
        self.diag * j + V::new(j.y, j.x) * self.off
    }
    fn normal(&self, rhs: V, old: V, enabled: [bool; 2], joint: bool) -> V {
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
    pub n: V,
    pub mu: f32,
    pub restitution: f32,
    pub rest: f32,
    pub coeff: Option<SoftCoeffs>,
    pub j: V,
    pub t: V,
    pub swept: bool,
    pub count: usize,
    pub normal: Axis,
    pub tangent: Axis,
    pub gap: V,
    pub approach: [f32; 2],
    pub responded: [bool; 2],
}
impl Row {
    pub fn width(&self) -> u64 {
        self.count as u64 * (1 + u64::from(self.joint.is_none()))
    }
    fn refresh(&mut self, b: &[Body]) {
        let [a, z] = self.ids.map(|i| &b[i]);
        let [ra, rz] = [(a, self.anchors[0]), (z, self.anchors[1])]
            .map(|(b, points)| points.map(|v| rotate(b.rot, v)));
        let delta = z.p - a.p;
        let d = [delta + (rz[0] - ra[0]), delta + (rz[1] - ra[1])];
        if self.joint.is_some() {
            self.n = if d[0] == V::ZERO {
                V::X
            } else {
                d[0].normalize_or_zero()
            };
        }
        self.gap = V::new(d[0].dot(self.n), d[1].dot(self.n)) - V::splat(self.rest);
        let arms = |dir| [ra, rz].map(|[x, y]| V::new(cross(x, dir), cross(y, dir)));
        let axis = |dir| Axis::new(arms(dir), a, z);
        self.normal = axis(self.n);
        self.tangent = axis(tangent_2d(self.n));
    }
    #[inline(always)]
    fn apply(&self, b: &mut [Body], j: V, t: V) {
        let p = self.n * (j.x + j.y) + tangent_2d(self.n) * (t.x + t.y);
        for (i, sign) in [(0, -1.), (1, 1.)] {
            let b = &mut b[self.ids[i]];
            b.v += p * (sign * b.mass.inv_mass);
            b.spin += sign
                * b.mass.inv_inertia
                * (self.normal.arm[i].dot(j) + self.tangent.arm[i].dot(t));
        }
    }
    fn capture(&mut self, b: &[Body], h: f32) {
        let [a, z] = self.ids.map(|i| &b[i]);
        let vn = array(self.normal.speed(a, z, self.n));
        for (i, &v) in vn.iter().enumerate().take(self.count) {
            let gap = array(self.gap)[i];
            if gap > 0. && v < 0. && self.approach[i] == f32::INFINITY {
                self.approach[i] = 0.;
                self.responded[i] = false;
            }
            if gap <= (-v * h).max(0.) && self.approach[i] != f32::INFINITY {
                self.approach[i] = self.approach[i].min(v);
            }
        }
    }
    fn warm(&mut self, b: &mut [Body]) {
        if self.joint.is_none() {
            let mask = V::new(f32::from(self.gap.x <= 0.), f32::from(self.gap.y <= 0.));
            self.t = self.t * mask;
            if self.swept {
                self.j = self.j * mask;
            }
        }
        self.apply(b, self.j, self.t);
    }
    fn solve<const RELAX: bool>(&mut self, b: &mut [Body], c: PhysicsConfig, h: f32) {
        let joint = self.joint.is_some();
        let s = self.coeff.unwrap_or(SoftCoeffs::HARD);
        if joint && RELAX && s.bias_rate > 0. {
            return;
        }
        let [a, z] = self.ids.map(|i| &b[i]);
        let vn = self.normal.speed(a, z, self.n);
        let seed = self.normal.product(self.j);
        // Mass scale, impulse scale and bias of one normal coordinate (D2 row evaluation).
        let soft = |gap: f32| {
            if RELAX {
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
            let bias = (s.bias_rate * (gap + c.slop).min(0.)).max(-cap);
            (s.mass_scale, s.impulse_scale, bias)
        };
        let scales = [soft(self.gap.x), soft(self.gap.y)];
        let rhs = |(mass, decay, bias): (f32, f32, f32), seed: f32, v: f32| {
            seed - mass * (v + bias) - decay * seed
        };
        let on = |gap| joint || gap <= 0. || !RELAX && !self.swept;
        let enabled = [on(self.gap.x), self.count == 2 && on(self.gap.y)];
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
        let limit = j * self.mu;
        let x = friction(self.gap.x, t.diag.x, vt.x, self.t.x, limit.x);
        let v = vt.y + t.off * (x - self.t.x);
        let y = friction(self.gap.y, t.diag.y, v, self.t.y, limit.y);
        let jt = V::new(x, y);
        self.apply(b, dj, jt - self.t);
        self.t = jt;
    }
    fn bounce(&mut self, b: &mut [Body], c: PhysicsConfig) {
        for i in 0..self.count {
            if self.joint.is_some()
                || !self.responded[i]
                || self.approach[i] >= -c.restitution_threshold
            {
                continue;
            }
            let [a, z] = self.ids.map(|i| &b[i]);
            let scale = a.p.length().max(z.p.length()).max(1.);
            if array(self.gap)[i] > scale.next_up() - scale {
                continue;
            }
            let k = array(self.normal.diag)[i];
            let v = array(self.normal.speed(a, z, self.n))[i];
            if k > 0. {
                let j = ((-self.restitution * self.approach[i] - v) / k).max(0.);
                self.apply(b, if i == 0 { V::X * j } else { V::Y * j }, V::ZERO);
            }
            self.approach[i] = f32::INFINITY;
        }
    }
}
fn root(roots: &mut [usize], mut i: usize) -> usize {
    while i != roots[i] {
        roots[i] = roots[roots[i]];
        i = roots[i];
    }
    i
}
impl SolverScratch {
    pub fn gather(&mut self, body: &Body) {
        self.gather_work.bump(|work| work.active_gathers += 1);
        self.bodies.push(*body);
    }

    pub fn clear(&mut self) {
        self.bodies.clear();
        self.previous.clear();
        self.observations.clear();
        self.maps.clear();
        self.deleted.clear();
        self.rows.clear();
        self.inserted = 0;
        self.ccd.sweeps.clear();
        self.ccd.impacts.clear();
        self.ccd.discovered.clear();
        self.ccd.clamped = 0;
    }
    pub fn solve(&mut self, w: &World, d: &Derived) -> Result<(), StepError> {
        let (c, gravity) = d.settings.unwrap();
        let l = *w.resource::<Limits>();
        let b = &mut self.bodies;
        let roots = &mut self.roots;
        roots.clear();
        roots.extend(0..b.len());
        let contacts = self.rows.iter().map(|r| r.ids);
        for [a, z] in contacts.chain(self.ccd.sweeps.iter().map(|s| s.1)) {
            if b[a].dynamic() && b[z].dynamic() {
                let [x, y] = [a, z].map(|i| root(roots, i));
                roots[x.max(y)] = x.min(y);
            }
        }
        for i in 0..b.len() {
            roots[i] = root(roots, i);
        }
        self.rows.sort_unstable_by_key(|r| {
            let [a, z] = r.ids;
            let island = roots[if b[a].dynamic() { a } else { z }];
            let order = (r.bucket, r.key, r.joint);
            (island, r.joint.is_some(), order)
        });
        let h = c.dt / c.substeps as f32;
        self.rows.iter_mut().for_each(|r| r.refresh(b));
        let mut episodes = false;
        for sub in 0..c.substeps {
            for body in b.iter_mut() {
                body.accelerate(vec2(gravity.acceleration), h);
                // Twice the maximum surface speed bounds every relative approach.
                let speed = body.v.x.abs() + body.v.y.abs() + body.spin.abs() * body.radius;
                episodes |= 4. * speed >= c.restitution_threshold;
            }
            if episodes {
                self.rows.iter_mut().for_each(|r| r.capture(b, h));
            }
            self.rows.iter_mut().for_each(|r| r.warm(b));
            for _ in 0..c.velocity_iterations {
                self.rows.iter_mut().for_each(|r| r.solve::<false>(b, c, h));
            }
            self.ccd.drift(b, (w, d), sub, c, l)?;
            for row in &mut self.rows {
                row.refresh(b);
                if c.relaxation_iterations != 0 {
                    row.solve::<true>(b, c, h);
                }
            }
            for _ in 1..c.relaxation_iterations {
                self.rows.iter_mut().for_each(|r| r.solve::<true>(b, c, h));
            }
            if episodes {
                self.rows.iter_mut().for_each(|r| r.bounce(b, c));
            }
        }
        let minimum = &mut self.minimum;
        minimum.clear();
        minimum.resize(b.len(), u16::MAX);
        let below = |v: f32, limit| v == 0. || v < limit;
        for (i, body) in b.iter_mut().enumerate().filter(|(_, b)| b.dynamic()) {
            let quiet = !body.wake
                && below(body.v.length(), c.linear_sleep_speed)
                && below(body.spin.abs(), c.angular_sleep_speed);
            body.saved.quiet_ticks = u16::from(quiet) * body.saved.quiet_ticks.saturating_add(1);
            minimum[roots[i]] = minimum[roots[i]].min(body.saved.quiet_ticks);
        }
        for [a, z] in self.rows.iter().map(|r| r.ids) {
            if b[a].moving_prescription() || b[z].moving_prescription() {
                minimum[roots[a]] = 0;
                minimum[roots[z]] = 0;
            }
        }
        for (i, b) in b.iter_mut().enumerate() {
            if b.dynamic() {
                let count = minimum[roots[i]];
                if count == 0 {
                    b.saved.quiet_ticks = 0;
                }
                let asleep = u32::from(count) >= c.quiet_ticks;
                b.saved.flags = if asleep { FLAG_ASLEEP } else { 0 };
                b.saved.linear = array(check_vec2(if asleep { V::ZERO } else { b.v })?);
                b.saved.angular = check_finite(if asleep { 0. } else { b.spin })?;
            }
            b.pose = planar(b.target.unwrap_or(b.pose))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/relax.rs"]
mod relaxation_tests;

#[cfg(all(test, debug_assertions))]
#[test]
fn seeded_duplicate_gather_counts_both_gathers_after_one_body_is_dropped() {
    let mut scratch = SolverScratch::default();
    let body = Body::default();
    scratch.gather(&body);
    scratch.gather(&body);
    scratch.bodies.pop();
    assert_eq!(scratch.bodies.len(), 1);
    assert_eq!(
        scratch.gather_work.take().active_gathers,
        2,
        "each gather counts even when the body is dropped"
    );
}
