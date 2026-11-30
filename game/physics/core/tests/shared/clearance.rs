//! Minimum material distance for bodies whose free path was constrained.
//! Measurements count distinct body-substeps of published attempts.
use super::*;
use wide::Point as P;

pub(crate) struct Solid {
    pub(crate) points: Vec<P>,
    pub(crate) faces: Vec<[usize; 3]>,
    pub(crate) radius: f64,
    pub(crate) volume: bool,
}
fn segment(p: P, a: P, b: P) -> P {
    let d = b - a;
    let t = (p - a).dot(d) / d.length_squared();
    a + d * if t.is_finite() { t.clamp(0., 1.) } else { 0. }
}
fn intersect(p: P, q: P, t: [P; 3]) -> bool {
    let [a, b, c] = t;
    let normal = (b - a).cross(c - a);
    let da = (p - a).dot(normal);
    let db = (q - a).dot(normal);
    if da == db || da * db > 0. {
        return false;
    }
    let x = p + (q - p) * (da / (da - db));
    (0..3).all(|i| normal.dot((t[(i + 1) % 3] - t[i]).cross(x - t[i])) >= 0.)
}
fn point_face(p: P, t: [P; 3]) -> f64 {
    let [a, b, c] = t;
    let n = (b - a).cross(c - a);
    let area = n.length_squared();
    if area > 0. && (0..3).all(|i| n.dot((t[(i + 1) % 3] - t[i]).cross(p - t[i])) >= 0.) {
        let h = n.dot(p - a);
        return h * h / area;
    }
    (0..3)
        .map(|i| (p - segment(p, t[i], t[(i + 1) % 3])).length_squared())
        .fold(f64::INFINITY, f64::min)
}
fn segments(a: P, b: P, c: P, d: P) -> f64 {
    let u = b - a;
    let v = d - c;
    let r = a - c;
    let axis = u.cross(v);
    let den = axis.length_squared();
    let near = [(a, c, d), (b, c, d), (c, a, b), (d, a, b)]
        .into_iter()
        .map(|(p, a, b)| (p - segment(p, a, b)).length_squared())
        .fold(f64::INFINITY, f64::min);
    if den == 0. {
        return near;
    }
    let s = v.cross(r).dot(axis) / den;
    let t = u.cross(r).dot(axis) / den;
    if (0. ..=1.).contains(&s) && (0. ..=1.).contains(&t) {
        near.min((r + u * s - v * t).length_squared())
    } else {
        near
    }
}
impl Solid {
    fn inside(&self, p: P) -> bool {
        if !self.volume {
            return false;
        }
        let centre =
            self.points.iter().copied().fold(P::ZERO, |s, p| s + p) / (self.points.len() as f64);
        self.faces.iter().all(|&f| {
            let [a, b, c] = f.map(|j| self.points[j]);
            let n = (b - a).cross(c - a);
            (p - a).dot(n) * (centre - a).dot(n) >= 0.
        })
    }
    fn edges(&self) -> Vec<[P; 2]> {
        if self.faces.is_empty() {
            return vec![[self.points[0], *self.points.last().unwrap()]];
        }
        self.faces
            .iter()
            .flat_map(|f| (0..3).map(|i| [self.points[f[i]], self.points[f[(i + 1) % 3]]]))
            .collect()
    }
    fn gap(&self, other: &Self) -> f64 {
        for (a, b) in [(self, other), (other, self)] {
            if b.inside(a.points[0]) {
                return -a.radius - b.radius;
            }
        }
        let edges = [self.edges(), other.edges()];
        let mut d = f64::INFINITY;
        for (i, (a, b)) in [(self, other), (other, self)].into_iter().enumerate() {
            for &f in &b.faces {
                let t = f.map(|j| b.points[j]);
                if edges[i].iter().any(|&[p, q]| intersect(p, q, t)) {
                    return -a.radius - b.radius;
                }
                for &p in &a.points {
                    d = d.min(point_face(p, t));
                }
            }
        }
        for &[a, b] in &edges[0] {
            for &[c, e] in &edges[1] {
                d = d.min(segments(a, b, c, e));
            }
        }
        d.sqrt() - self.radius - other.radius
    }
}

pub(crate) fn authored(root: Pose, local: Pose, p: impl Into<P>) -> P {
    P::from(root.translation)
        + wide::rotate_unit(
            root.rotation,
            P::from(local.translation) + wide::rotate_unit(local.rotation, p.into()),
        )
}

#[derive(Default)]
pub(crate) struct Progress {
    trial: std::collections::BTreeMap<(u64, u32), f64>,
    pub(crate) total: u64,
    pub(crate) max: f64,
    pub(crate) attempts: u64,
    missing: bool,
}
impl Progress {
    pub(crate) fn reset(&mut self) {
        self.trial.clear();
        self.missing = false;
    }
    pub(crate) fn publish(&mut self) {
        assert!(
            !self.missing,
            "accepted flight has an unreadable material pose"
        );
        if !self.trial.is_empty() && std::env::var_os("PHYSICS_SWEEP_WITNESS").is_some() {
            for (&(sub, root), gap) in &self.trial {
                eprintln!(
                    "clear-hold tick {} substep {sub} root {root} gap {gap}",
                    self.attempts
                );
            }
        }
        self.total += self.trial.len() as u64;
        self.attempts += 1;
        self.max = self.trial.values().fold(self.max, |g, &v| g.max(v));
        self.reset();
    }
    pub(super) fn interval(
        &mut self,
        sub: u64,
        d: &Derived,
        b: &[Body],
        flight: &[Flight],
        from: f32,
        to: f32,
        slop: f32,
    ) {
        if self
            .try_interval(sub, d, b, flight, from, to, slop)
            .is_err()
        {
            self.missing = true;
        }
    }
    fn try_interval(
        &mut self,
        sub: u64,
        d: &Derived,
        b: &[Body],
        flight: &[Flight],
        from: f32,
        to: f32,
        slop: f32,
    ) -> Result<(), StepError> {
        if to <= from || !flight.iter().any(|f| f.clamped || f.projected) {
            return Ok(());
        }
        let sample = |i: usize, t| at_time(d, b, flight, (i, 0.), t).map(|x| x.0);
        for (i, state) in flight.iter().enumerate() {
            if !b[i].dynamic()
                || !(state.clamped
                    || state.projected
                        && b[i].v == V::ZERO
                        && sample(i, from)?.pose == sample(i, to)?.pose)
            {
                continue;
            }
            let mut previous = None;
            let mut throughout = false;
            for k in 0..=256 {
                if throughout {
                    break;
                }
                let t = if k == 256 {
                    to
                } else {
                    from + (to - from) * (k as f32 / 256.)
                };
                let body = sample(i, t)?;
                if let Some((_, a)) = state.carrier {
                    let mut free = b[i];
                    if t > a.at {
                        free.unconstrained(t - a.at, *state)?;
                    }
                    if free.pose == body.pose {
                        continue;
                    }
                }
                let placements: Vec<_> = b
                    .iter()
                    .enumerate()
                    .map(|(j, _)| sample(j, t).map(|b| b.pose))
                    .collect::<Result<_, _>>()?;
                if previous.as_ref() == Some(&placements) {
                    continue;
                }
                previous = Some(placements);
                let mut gap = f64::INFINITY;
                let band = f64::from(slop) + 4.66e-10;
                'parts: for id in d.family(body.id.index) {
                    let Some(p) = d.get(id).filter(|p| p.collider.is_some_and(|c| !c.sensor))
                    else {
                        continue;
                    };
                    let parts = p.material_shapes(body.pose);
                    for j in d.ids() {
                        let q = d.get(j).unwrap();
                        if q.body.id == body.id
                            || !p.allows(q)
                            || !q.collider.is_some_and(|c| !c.sensor)
                        {
                            continue;
                        }
                        let slot = b.iter().position(|x| x.id == q.body.id);
                        let pose = slot.map_or(q.body.pose, |k| previous.as_ref().unwrap()[k]);
                        let delta = P::from(body.pose.translation) - pose.translation.into();
                        let reach = f64::from(p.body.radius + q.body.radius)
                            + p.body
                                .mass
                                .local_centre
                                .iter()
                                .chain(&q.body.mass.local_centre)
                                .map(|x| f64::from(x.abs()))
                                .sum::<f64>();
                        if delta.length() - reach > gap {
                            continue;
                        }
                        for (index, other) in q.material_shapes(pose).into_iter().enumerate() {
                            for a in &parts {
                                let distance = a.gap(&other);
                                gap = gap.min(distance);
                                if distance <= band {
                                    if state.carrier.is_none() {
                                        throughout = match slot {
                                            None => true,
                                            Some(j)
                                                if flight[j].carrier.is_none()
                                                    && flight[j].clamped =>
                                            {
                                                true
                                            }
                                            Some(j)
                                                if flight[j].carrier.is_none()
                                                    && b[j].spin == Default::default()
                                                    && array(b[j].v)
                                                        .into_iter()
                                                        .filter(|&v| v != 0.)
                                                        .count()
                                                        <= 1 =>
                                            {
                                                // A rounded translation on one coordinate stays
                                                // on the segment. Convex distance attains its
                                                // maximum at one of the two ends.
                                                let end = sample(j, to)?.pose;
                                                end == pose
                                                    || a.gap(&q.material_shapes(end)[index]) <= band
                                            }
                                            _ => false,
                                        };
                                    }
                                    break 'parts;
                                }
                            }
                        }
                    }
                }
                if gap > f64::from(slop) + 4.66e-10 {
                    let v = self.trial.entry((sub, body.id.index)).or_insert(0.);
                    *v = v.max(gap);
                }
            }
        }
        Ok(())
    }
}
impl Drop for Progress {
    fn drop(&mut self) {
        if self.attempts > 0 {
            eprintln!("progress {} {} {}", self.attempts, self.total, self.max);
        }
    }
}

#[test]
fn a_stationary_sphere_beside_a_finite_face_is_clear() {
    let face = Solid {
        points: vec![P([0., 0., 0.]), P([0., 0., 1.]), P([1., 0., 0.])],
        faces: vec![[0, 1, 2]],
        radius: 0.,
        volume: false,
    };
    let sphere = |x: f64| Solid {
        points: vec![P([x, 0.1, 0.25])],
        faces: vec![],
        radius: 0.1,
        volume: false,
    };
    assert!(sphere(0.25).gap(&face).abs() < 1e-12);
    assert!(sphere(-0.2).gap(&face) > 0.12);
}
