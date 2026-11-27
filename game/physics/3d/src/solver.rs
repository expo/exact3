mod row;
use super::*;
pub(crate) use row::*;

pub(crate) type MapRow = (
    ManifoldKey,
    Option<ManifoldMeta3D>,
    ManifoldImpulse3D,
    Option<(ManifoldImpulse3D, u32)>,
    u32,
);
#[derive(Default)]
pub(crate) struct SolverScratch {
    pub bodies: Vec<Body>,
    pub gather_work: WorkCell,
    roots: Vec<usize>,
    minimum: Vec<u16>,
    order: Vec<RowOrder>,
    sequence: Vec<usize>,
    pub previous: Vec<ManifoldKey>,
    pub observations: Vec<(Pair, bool)>,
    pub maps: Vec<MapRow>,
    pub deleted: Vec<(Entity, ManifoldKey)>,
    pub inserted: u64,
    pub rows: Vec<Row>,
    pub geometry: GeoScratch,
    pub degraded: u64,
    pub visits: u64,
    pub ccd: ccd::Drift,
}
pub(crate) type Sweep = (ManifoldKey, [usize; 2], f32);
/// A row's island, kind, gravity bucket, manifold key and joint, then its index.
type RowOrder = (usize, bool, i32, ManifoldKey, Option<Entity>, usize);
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
        self.degraded = 0;
        self.visits = 0;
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
        // Sort small keys; the passes visit rows through them.
        self.order.clear();
        self.order
            .extend(self.rows.iter().enumerate().map(|(i, r)| {
                let [a, z] = r.ids;
                let island = roots[if b[a].dynamic() { a } else { z }];
                (island, r.joint.is_some(), r.bucket, r.key, r.joint, i)
            }));
        self.order.sort_unstable();
        self.sequence.clear();
        self.sequence.extend(self.order.iter().map(|o| o.5));
        let (rows, sequence) = (&mut self.rows, &self.sequence);
        let h = c.dt / c.substeps as f32;
        for &i in sequence {
            rows[i].prepare();
            rows[i].refresh(b)
        }
        let mut episodes = false;
        for sub in 0..c.substeps {
            for body in b.iter_mut() {
                body.accelerate(vec3(gravity.acceleration), h);
                // Twice the maximum surface speed bounds every relative approach.
                let speed = body.v.x.abs()
                    + body.v.y.abs()
                    + body.v.z.abs()
                    + body.spin.length() * body.radius;
                episodes |= 4. * speed >= c.restitution_threshold;
            }
            if episodes {
                for &i in sequence {
                    rows[i].capture(b, h);
                }
            }
            for &i in sequence {
                rows[i].warm(b);
            }
            for _ in 0..c.velocity_iterations {
                for &i in sequence {
                    self.visits += rows[i].solve::<false>(b, c, h);
                }
            }
            self.ccd.drift(b, (w, d), sub, c, l)?;
            for &i in sequence {
                rows[i].relax_refresh(b);
                if c.relaxation_iterations != 0 {
                    self.visits += rows[i].solve::<true>(b, c, h);
                }
            }
            for _ in 1..c.relaxation_iterations {
                for &i in sequence {
                    self.visits += rows[i].solve::<true>(b, c, h);
                }
            }
            if episodes {
                for &i in sequence {
                    rows[i].bounce(b, c);
                }
            }
        }
        let minimum = &mut self.minimum;
        minimum.clear();
        minimum.resize(b.len(), u16::MAX);
        let below = |v: f32, limit| v == 0. || v < limit;
        for (i, body) in b.iter_mut().enumerate().filter(|(_, b)| b.dynamic()) {
            let quiet = !body.wake
                && below(body.v.length(), c.linear_sleep_speed)
                && below(body.spin.length(), c.angular_sleep_speed);
            body.saved.quiet_ticks = u16::from(quiet)
                * body
                    .saved
                    .quiet_ticks
                    .saturating_add(1)
                    .min(c.quiet_ticks as u16);
            minimum[roots[i]] = minimum[roots[i]].min(body.saved.quiet_ticks);
        }
        for [a, z] in self.rows.iter().map(|r| r.ids) {
            let moving = |b: &Body| {
                b.target.is_some() && (b.prescribed_linear != V::ZERO || b.spin != V::ZERO)
            };
            if moving(&b[a]) || moving(&b[z]) {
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
                b.saved.linear = array(check_vec3(if asleep { V::ZERO } else { b.v })?);
                b.saved.angular = array(check_vec3(if asleep { V::ZERO } else { b.spin })?);
            }
            b.pose = rigid_pose(b.target.unwrap_or(b.pose))?;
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
