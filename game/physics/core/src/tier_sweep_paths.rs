//! The changed trajectories of one substep, including those an impact
//! adds. The step replays any pair these bounds discover before publication.
use super::*;

impl Body {
    pub(crate) fn check_sweep_domain(&self, h: f32, radius: f32) -> Result<(), StepError> {
        let max_component = |v: V| array(v).into_iter().map(f32::abs).fold(0., f32::max);
        let target = self.target.unwrap_or(self.pose).translation;
        let support = max_component(self.p).max(self.radius);
        let coordinate = max_component(self.origin())
            .max(target.x.abs())
            .max(target.y.abs())
            .max(target.z.abs());
        let rate = max_component(self.v)
            .max(max_component(self.prescribed_linear))
            .max(self.angular_component());
        let rate = f64::from(rate) * f64::from(h.max(1.));
        let (bound, value) = if coordinate > SWEEP_MAX_COORDINATE {
            (SweepBound::Coordinate, f64::from(coordinate))
        } else if support > SWEEP_MAX_SUPPORT_COORDINATE {
            (SweepBound::SupportCoordinate, f64::from(support))
        } else if rate > f64::from(SWEEP_MAX_RATE) {
            (SweepBound::Rate, rate)
        } else if radius < SWEEP_MIN_RADIUS {
            (SweepBound::SolidRadius, f64::from(radius))
        } else {
            return Ok(());
        };
        Err(StepError::SweepDomain {
            body: self.id,
            bound,
            value_bits: value.to_bits(),
        })
    }
}

/// Compare the actual shared-clock advance, including the rounding of its sum.
pub(super) fn can_recheck(start: f32, clock: f32, next: f32) -> bool {
    let delta = f64::from(next) - f64::from(clock);
    delta > 0. && delta >= (f64::from(clock) - f64::from(start)) / 8.
}

#[test]
fn exhausted_partial_certificates_make_counted_progress() {
    assert!(!can_recheck(0., 0.5, 0.53125));
    assert!(can_recheck(0., 0.5, 0.5625));
    assert!(can_recheck(0., 0., f32::from_bits(1)));
    assert!(!can_recheck(0.5, 0.5, 0.5));
}

/// The held placement was certified through the meeting. Restart there,
/// retaining planes previously recorded by a mobile neighbour on this end.
pub(super) fn release_cluster(f: &mut [Flight], i: usize, at: f32) {
    f[i].clamped = false;
    f[i].at = at;
    for j in 0..f.len() {
        let other = f[j];
        for &(n, partner) in &other.planes[..other.plane_count] {
            let state = &mut f[i];
            if partner == i
                && state.plane_count < 3
                && !state.planes[..state.plane_count].contains(&(-n, j))
            {
                state.planes[state.plane_count] = (-n, j);
                state.plane_count += 1;
            }
        }
    }
}

#[test]
fn clamp_law_released_end_keeps_the_incident_earlier_plane() {
    let mut flights = [Flight::default(); 2];
    flights[0].clamped = true;
    flights[1].planes[0] = (V::Y, 0);
    flights[1].plane_count = 1;
    release_cluster(&mut flights, 0, 0.125);
    assert_eq!(flights[0].at, 0.125);
    assert_eq!(&flights[0].planes[..flights[0].plane_count], &[(-V::Y, 1)]);
}

/// Minimize the mass-weighted change in centre velocities across every active
/// contact. A mobile partner supplies an equal and opposite impulse.
#[cfg(test)]
pub(super) fn clamp_velocity(
    b: &[Body],
    f: &[Flight],
    ids: [usize; 2],
    n: V,
    changed: &mut Vec<(usize, V)>,
) -> Option<[V; 2]> {
    clamp_velocity_at(b, f, ids, n, changed, |i| Some(b[i].v))
}

pub(super) fn contact_response(
    d: &Derived,
    b: &[Body],
    f: &[Flight],
    ids: [usize; 2],
    n: V,
    clock: f32,
    changed: &mut Vec<(usize, V)>,
) -> Result<Option<[V; 2]>, StepError> {
    if ids
        .into_iter()
        .any(|i| b[i].moving_prescription() || f[i].carrier.is_some())
    {
        return Ok(None);
    }
    let mut refusal = None;
    let response = clamp_velocity_at(b, f, ids, n, changed, |i| {
        match at_time(d, b, f, (i, 0.), clock) {
            Ok((state, ..)) => Some(state.v),
            Err(error) => {
                refusal = Some(error);
                None
            }
        }
    });
    refusal.map_or(Ok(response), Err)
}

pub(super) fn clamp_velocity_at(
    b: &[Body],
    f: &[Flight],
    ids: [usize; 2],
    n: V,
    changed: &mut Vec<(usize, V)>,
    mut carried: impl FnMut(usize) -> Option<V>,
) -> Option<[V; 2]> {
    let inverse = |i: usize| {
        if b[i].dynamic() && !f[i].clamped {
            b[i].mass.inv_mass
        } else {
            0.
        }
    };
    let mut speed = |i: usize| {
        if f[i].carrier.is_some() {
            carried(i)
        } else if f[i].clamped {
            Some(V::ZERO)
        } else {
            Some(b[i].v)
        }
    };
    let inv = ids.map(inverse);
    let v = [speed(ids[0])?, speed(ids[1])?];
    let mass = (n * inv[0] + n * inv[1]).dot(n);
    if n == V::ZERO || inv == [0.; 2] {
        return None;
    }
    let closing = (v[0] - v[1]).dot(n);
    let impulse = closing.max(0.) / mass;
    let first = [v[0] - n * (inv[0] * impulse), v[1] + n * (inv[1] * impulse)];
    if mass.is_normal()
        && closing.is_finite()
        && first
            .iter()
            .all(|&v| array(v).into_iter().all(f32::is_finite))
        && ids.into_iter().enumerate().all(|(end, i)| {
            inv[end] == 0.
                || f[i].planes[..f[i].plane_count].iter().all(|&(axis, j)| {
                    let other = if j == ids[1 - end] {
                        first[1 - end]
                    } else {
                        let Some(v) = speed(j) else { return false };
                        v
                    };
                    axis.dot(first[end] - other) <= 0.
                })
        })
    {
        return Some(first);
    }

    let mut roots = ids.to_vec();
    let mut edges = vec![Plane {
        ends: [0, 1],
        normal: wide_vector(n),
    }];
    let mut i = 0;
    while i < roots.len() {
        let root = roots[i];
        if inverse(root) > 0. {
            for &(axis, partner) in &f[root].planes[..f[root].plane_count] {
                add_plane(&mut roots, &mut edges, i, axis, partner);
            }
        }
        i += 1;
    }
    let origin: Vec<_> = roots
        .iter()
        .map(|&i| speed(i).map(wide_vector))
        .collect::<Option<_>>()?;
    let inverse: Vec<_> = roots.iter().map(|&i| f64::from(inverse(i))).collect();
    let answer = nearest(&origin, &edges, &inverse)?;
    for ((&slot, &velocity), &weight) in roots[2..].iter().zip(&answer[2..]).zip(&inverse[2..]) {
        let velocity = narrow_vector(velocity);
        if weight > 0. && velocity != b[slot].v {
            changed.push((slot, velocity));
        }
    }
    Some([narrow_vector(answer[0]), narrow_vector(answer[1])])
}

#[derive(Clone, Copy, PartialEq)]
struct Plane {
    ends: [usize; 2],
    normal: wide::Point,
}
impl Plane {
    fn closing(&self, velocities: &[wide::Point]) -> f64 {
        let [i, j] = self.ends;
        (velocities[i] - velocities[j]).dot(self.normal)
    }
}

/// A plane may be reached from either body in its connected component.
fn add_plane(roots: &mut Vec<usize>, edges: &mut Vec<Plane>, i: usize, axis: V, other: usize) {
    let j = roots.iter().position(|&r| r == other).unwrap_or_else(|| {
        roots.push(other);
        roots.len() - 1
    });
    let plane = if i < j {
        Plane {
            ends: [i, j],
            normal: wide_vector(axis),
        }
    } else {
        Plane {
            ends: [j, i],
            normal: wide_vector(-axis),
        }
    };
    if !edges.contains(&plane) {
        edges.push(plane);
    }
}

/// Row adjacency and component storage retained by this session. Fixed
/// supports terminate a component and can border several separate piles.
#[derive(Default)]
pub(super) struct Loads {
    heads: Vec<usize>,
    next: Vec<[usize; 2]>,
    slots: Vec<usize>,
    visited: Vec<bool>,
    roots: Vec<usize>,
    planes: Vec<Plane>,
}

impl Loads {
    #[cfg(test)]
    pub(super) fn held_bytes(&self) -> usize {
        use crate::work_laws::bytes;
        bytes(&self.heads)
            + bytes(&self.next)
            + bytes(&self.slots)
            + bytes(&self.visited)
            + bytes(&self.roots)
            + bytes(&self.planes)
    }
}

/// Relaxation visits contact rows in order. A later row can close a plane
/// again along a column whose placement already exhausted its sweep. Apply
/// the remaining support impulse to the whole loaded component before drift
/// resumes or the island tests its settled speed.
impl Drift {
    /// Whether `relax_held_supports` can change a velocity this substep.
    pub(crate) fn holds_supports(&self) -> bool {
        !self.sweeps.is_empty()
            && self
                .flight
                .iter()
                .any(|f| f.clamped && f.projected && f.carrier.is_none())
    }
    /// `order(k)` is the row visited `k`th, and `loaded(r)` tells whether row
    /// `r` bears load, read where the solver keeps that row's live impulses
    /// and gaps.
    pub(crate) fn relax_held_supports(
        &mut self,
        b: &mut [Body],
        rows: &[Row],
        order: impl Fn(usize) -> usize,
        loaded: impl Fn(usize) -> bool,
    ) {
        if !self.holds_supports() {
            return;
        }
        let Loads {
            heads,
            next,
            slots,
            visited,
            roots,
            planes,
        } = &mut self.loads;
        const END: usize = usize::MAX;
        heads.clear();
        heads.resize(b.len(), END);
        next.resize(rows.len(), [END; 2]);
        slots.clear();
        slots.resize(b.len(), END);
        visited.clear();
        visited.resize(b.len(), false);
        for at in (0..rows.len()).rev() {
            let k = order(at);
            let row = &rows[k];
            if loaded(k)
                && row
                    .ids
                    .iter()
                    .all(|&i| !b[i].moving_prescription() && self.flight[i].carrier.is_none())
            {
                for (e, i) in row.ids.into_iter().enumerate() {
                    next[k][e] = std::mem::replace(&mut heads[i], k);
                }
            }
        }
        for (start, f) in self.flight.iter().enumerate() {
            if !f.clamped || !f.projected || visited[start] || f.carrier.is_some() {
                continue;
            }
            roots.clear();
            planes.clear();
            roots.push(start);
            slots[start] = 0;
            let mut i = 0;
            while i < roots.len() {
                let root = roots[i];
                if b[root].dynamic() {
                    visited[root] = true;
                    let mut k = heads[root];
                    while k != END {
                        let row = &rows[k];
                        let end = usize::from(row.ids[1] == root);
                        let other = row.ids[1 - end];
                        if slots[other] == END {
                            slots[other] = roots.len();
                            roots.push(other);
                        }
                        if !b[other].dynamic() || !visited[other] {
                            planes.push(Plane {
                                ends: row.ids.map(|r| slots[r]),
                                normal: wide_vector(row.n),
                            });
                        }
                        k = next[k][end];
                    }
                }
                i += 1;
            }
            for &k in roots.iter() {
                slots[k] = END;
            }
            if !planes.is_empty() {
                let v: Vec<_> = roots.iter().map(|&k| wide_vector(b[k].v)).collect();
                let inv: Vec<_> = roots
                    .iter()
                    .map(|&k| f64::from(b[k].mass.inv_mass))
                    .collect();
                if let Some(answer) = nearest(&v, planes, &inv) {
                    for (&k, velocity) in roots.iter().zip(answer) {
                        if b[k].dynamic() {
                            b[k].v = narrow_vector(velocity);
                        }
                    }
                }
            }
        }
    }
}

/// A binding plane expressed in the orthonormal basis of the earlier planes
/// and one new direction. All inner products use the inverse mass metric.
struct Binding {
    index: usize,
    axis: Vec<wide::Point>,
    previous: Vec<f64>,
    norm: f64,
    shift: f64,
}

fn bind(
    index: usize,
    plane: Plane,
    origin: &[wide::Point],
    inv: &[f64],
    active: &[Binding],
) -> Result<Binding, Vec<f64>> {
    let [a, b] = plane.ends;
    let mut axis = vec![wide::Point::ZERO; origin.len()];
    axis[a] = plane.normal;
    axis[b] = -plane.normal;
    let mut previous = vec![0.; active.len()];
    // A second pass keeps nearly parallel contact normals orthogonal.
    for _ in 0..2 {
        for (coef, prior) in previous.iter_mut().zip(active) {
            let scale = axis
                .iter()
                .zip(&prior.axis)
                .zip(inv)
                .map(|((n, q), w)| n.dot(*q) * w)
                .sum::<f64>();
            *coef += scale;
            for (n, q) in axis.iter_mut().zip(&prior.axis) {
                *n = *n - *q * scale;
            }
        }
    }
    let norm = axis
        .iter()
        .zip(inv)
        .map(|(n, w)| n.length_squared() * w)
        .sum::<f64>()
        .sqrt();
    if norm <= 32. * f64::EPSILON * ((inv[a] + inv[b]) * plane.normal.length_squared()).sqrt() {
        return Err(previous);
    }
    for n in &mut axis {
        *n = *n / norm;
    }
    let shift = (plane.closing(origin)
        - previous
            .iter()
            .zip(active)
            .map(|(c, q)| c * q.shift)
            .sum::<f64>())
        / norm;
    Ok(Binding {
        index,
        axis,
        previous,
        norm,
        shift,
    })
}

/// Convert coordinates in the orthonormal basis to plane multipliers.
fn back_substitute(v: &mut [f64], active: &[Binding]) {
    for j in (0..v.len()).rev() {
        v[j] /= active[j].norm;
        let multiplier = v[j];
        for (old, c) in v[..j].iter_mut().zip(&active[j].previous) {
            *old -= c * multiplier;
        }
    }
}

fn release(
    active: &mut Vec<Binding>,
    k: usize,
    planes: &[Plane],
    origin: &[wide::Point],
    inv: &[f64],
) -> Option<()> {
    let tail = active.split_off(k);
    for row in tail.into_iter().skip(1) {
        active.push(bind(row.index, planes[row.index], origin, inv, active).ok()?);
    }
    Some(())
}

/// Project onto all inequalities by adding a violated plane to the binding
/// set. A negative multiplier would pull at a contact. Move only until that
/// impulse reaches zero, release its plane, then solve the remaining set.
fn nearest(origin: &[wide::Point], planes: &[Plane], inv: &[f64]) -> Option<Vec<wide::Point>> {
    let mut best = origin.to_vec();
    let mut active = Vec::<Binding>::new();
    let mut impulses = vec![0.; planes.len()];
    // A completed pivot reaches the optimum on one binding subset. There
    // are at most 2^P subsets. Within a pivot each partial step drops a row.
    let subsets = 1usize
        .checked_shl(planes.len().min(usize::BITS as usize) as u32)
        .unwrap_or(usize::MAX);
    for _ in 0..subsets {
        let Some((enter, plane)) = planes.iter().enumerate().find(|(i, p)| {
            let [a, b] = p.ends;
            let tolerance = 64.
                * f64::EPSILON
                * (1.
                    + (0..3)
                        .map(|k| p.normal.0[k].abs() * (best[a].0[k].abs() + best[b].0[k].abs()))
                        .sum::<f64>());
            p.closing(&best) > tolerance && !active.iter().any(|a| a.index == *i)
        }) else {
            return Some(best);
        };
        // A tighter affine plane can have the same mobile direction as
        // one already binding. Transfer its dual impulse up to the first
        // zero multiplier. The primal velocity stays fixed during this step.
        loop {
            match bind(enter, *plane, origin, inv, &active) {
                Ok(row) => {
                    active.push(row);
                    break;
                }
                Err(mut coefficients) => {
                    back_substitute(&mut coefficients, &active);
                    let (k, step) = active
                        .iter()
                        .zip(&coefficients)
                        .enumerate()
                        .filter(|(_, (_, c))| **c > 0.)
                        .map(|(k, (row, c))| (k, impulses[row.index] / c))
                        .min_by(|a, b| a.1.total_cmp(&b.1))?;
                    for (row, c) in active.iter().zip(coefficients) {
                        impulses[row.index] = (impulses[row.index] - step * c).max(0.);
                    }
                    impulses[enter] += step;
                    impulses[active[k].index] = 0.;
                    release(&mut active, k, planes, origin, inv)?;
                }
            }
        }
        loop {
            let mut trial: Vec<_> = active.iter().map(|a| a.shift).collect();
            back_substitute(&mut trial, &active);
            let leaving = active
                .iter()
                .zip(&trial)
                .enumerate()
                .filter(|(_, (_, l))| **l < 0.)
                .map(|(i, (a, l))| {
                    let old = impulses[a.index];
                    (i, old / (old - l))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((leave, fraction)) = leaving {
                for (a, lambda) in active.iter().zip(&trial) {
                    let old = &mut impulses[a.index];
                    *old = (*old + fraction * (lambda - *old)).max(0.);
                }
                impulses[active[leave].index] = 0.;
                release(&mut active, leave, planes, origin, inv)?;
            } else {
                best.copy_from_slice(origin);
                for (a, lambda) in active.iter().zip(trial) {
                    impulses[a.index] = lambda;
                    for ((v, n), w) in best.iter_mut().zip(&a.axis).zip(inv) {
                        *v = *v - *n * (a.shift * w);
                    }
                }
                break;
            }
        }
    }
    None
}

/// Measure the attachment plane from authored material before rounding
/// either world placement. A rounded face normal can miss a long box tip.
#[allow(clippy::too_many_arguments)]
pub(super) fn attach(
    owner: &Body,
    mobile: &Body,
    obstacle: &Body,
    parts: [(&Proxy, usize); 2],
    outward: V,
    at: f32,
    round: bool,
    slop: f32,
) -> wide::Anchor {
    let [(m, mp), (w, wp)] = parts;
    let local = |n: V| wide::rotate_unit(owner.pose.rotation.inverse(), wide_vector(n)).unit();
    let gap = |dir: wide::Point| {
        let n = wide::rotate_unit(owner.pose.rotation, dir);
        m.authored_support(mp, mobile, owner.pose.translation, n)
            + w.authored_support(wp, obstacle, owner.pose.translation, -n)
    };
    let wm = w.parts.placed(obstacle);
    let mm = m.parts.placed(mobile);
    let dir = local(outward);
    let axis = local(wm.part(wp).separating_axis(&mm.part(mp), outward));
    let mut anchor = wide::Anchor::new(
        owner.pose,
        mobile.pose,
        at,
        round,
        owner.angular_component() == 0.,
    );
    anchor.gap = gap(dir);
    anchor.normal = dir;
    for n in [wide::Anchor::principal(dir), axis] {
        let height = gap(n);
        if height > anchor.gap {
            anchor.gap = height;
            anchor.normal = n;
        }
    }
    anchor.depth = slop * 0.875;
    anchor
}

/// Name each contacting root and the prescribed root determining its placement.
pub(super) fn refuse(b: &[Body], flight: &[Flight], ids: [usize; 2]) -> Result<(), StepError> {
    let [a, z] = ids.map(|i| b[i].id);
    let contact = Pair::new(a, z)?;
    let mut sources = ids.map(|i| {
        b[flight[i]
            .carrier
            .map(|c| c.0)
            .or(flight[i].fixed_by)
            .unwrap_or(i)]
        .id
    });
    if sources == [a, z] {
        return Err(StepError::IncompatiblePrescribedPaths(contact));
    }
    if a > z {
        sources.swap(0, 1);
    }
    Err(StepError::PrescribedSqueeze { contact, sources })
}

/// What holds a swept pair this tick: nothing yet (`Open`), a response that
/// was no strike (`Responded`), a strike (`Impact`), or the manifold it rested
/// on when the step gathered it. Physical support and whether a strike has
/// occurred are separate: a slow response supports a pair without striking it.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Support {
    Open,
    Responded,
    Impact,
    Manifold,
}

impl Support {
    pub(crate) fn at_gap(gap: f32, slop: f32) -> Self {
        if gap <= slop {
            Self::Manifold
        } else {
            Self::Open
        }
    }
    /// Records a response, and whether it was a strike.
    pub(super) fn respond(&mut self, struck: bool) {
        *self = match (*self, struck) {
            (Self::Open | Self::Responded, true) => Self::Impact,
            (Self::Open, false) => Self::Responded,
            (kept, _) => kept,
        };
    }
    /// Whether a response has held the pair this tick.
    pub(super) fn responded(self) -> bool {
        matches!(self, Self::Responded | Self::Impact)
    }
    /// Whether the pair was open when gathered and has not been struck.
    pub(super) fn unstruck(self) -> bool {
        matches!(self, Self::Open | Self::Responded)
    }
}

/// Whether a response is an impact (LLP 1188 D7): a pair open when the step
/// gathered it and not yet struck this tick that closes faster than a body
/// may sleep, or a pair resting on its manifold or already struck this tick
/// that closes faster than the restitution threshold, the speed a contact
/// answers with a bounce. A resting, rolling or sliding pair's responses hold
/// it on its surface and are contacts, which the touching set reports.
pub(super) fn strikes(support: Support, normal_speed: f32, config: PhysicsConfig) -> bool {
    let threshold = if support.unstruck() {
        config.linear_sleep_speed
    } else {
        config.restitution_threshold
    };
    -normal_speed > threshold
}

/// A closing witness of a moving or rebounding pair requires a response at
/// geometric contact, including a witness at the substep's end.
pub(super) fn owes_impact(
    normal_speed: f32,
    moving: bool,
    restitution: f32,
    config: PhysicsConfig,
) -> bool {
    normal_speed < -1e-6
        && (moving || restitution > 0. && normal_speed < -config.restitution_threshold)
}

/// Contacts on one plane. The fastest geometric contact remains the fallback
/// when the face cannot stay together during a substep.
pub(super) struct ClosingFace {
    fastest: Option<(f32, [V; 2])>,
    speed_range: [f32; 2],
    sum: [V; 2],
    speed_sum: f32,
    count: u32,
}

impl ClosingFace {
    pub(super) fn new() -> Self {
        Self {
            fastest: None,
            speed_range: [f32::INFINITY, f32::NEG_INFINITY],
            sum: [V::ZERO; 2],
            speed_sum: 0.,
            count: 0,
        }
    }

    pub(super) fn add(&mut self, speed: f32, arms: [V; 2], touching: bool, share: bool) {
        if touching && self.fastest.is_none_or(|old| speed < old.0) {
            self.fastest = Some((speed, arms));
        }
        if share {
            self.speed_range[0] = self.speed_range[0].min(speed);
            self.speed_range[1] = self.speed_range[1].max(speed);
            self.speed_sum += speed;
            self.sum[0] += arms[0];
            self.sum[1] += arms[1];
            self.count += 1;
        }
    }

    pub(super) fn witness(&self, tolerance: f32) -> Option<(f32, [V; 2])> {
        let fastest = self.fastest?;
        if self.count > 1
            && self.speed_range[1] - self.speed_range[0] <= tolerance
            && self.speed_range[1] < 0.
        {
            let count = self.count as f32;
            Some((self.speed_sum / count, self.sum.map(|arm| arm / count)))
        } else {
            Some(fastest)
        }
    }
}

/// Rotation and recovery of an offset root round both placed endpoints.
pub(super) fn angular_span(b: &Body, rate: f32, reach: f32, h: f32) -> f32 {
    32. * (1. + rate * h) * (reach + 2. * b.mass.local_centre.iter().map(|x| x.abs()).sum::<f32>())
}

/// Upper bound on support displacement from placing a moving body at two
/// rounded times. A stationary coordinate contributes no translation error.
#[inline]
pub(super) fn drift_error(b: &Body, linear: V, rate: f32, reach: f32, n: V, h: f32) -> f32 {
    // The centre and the recovered root each round, even on a discrete nonturning partner.
    let swept = b.rigid.ccd_mode & !NO_SLEEP == CcdMode::SWEPT;
    let offset = if swept { V::ZERO } else { b.centre_offset() };
    if linear == V::ZERO && offset == V::ZERO && rate == 0. {
        return 2. * f32::EPSILON;
    }
    let (n, p, l, o) = (array(n), array(b.origin()), array(linear), array(offset));
    let mut span = 0.;
    for i in 0..p.len() {
        if l[i] != 0. {
            span += n[i].abs() * (2. * p[i].abs() + 8. * l[i].abs() * h);
        }
    }
    if offset != V::ZERO {
        for i in 0..p.len() {
            if o[i] != 0. {
                span += 4. * n[i].abs() * (p[i].abs() + o[i].abs());
            }
        }
    }
    if rate != 0. {
        span += angular_span(b, rate, reach, h);
    }
    2. * f32::EPSILON + span * f32::EPSILON
}
/// At the final clock both roots snap to their authored targets. Only
/// relative displacement into the tested plane spends its resting depth.
pub(super) fn target_snap(
    bodies: &[Body],
    flight: &[Flight],
    ids: [usize; 2],
    reach: [f32; 2],
    end: f32,
    last: bool,
) -> Result<impl Fn(V) -> f32, StepError> {
    let mut relative = wide::Point::ZERO;
    let mut angular = 0.;
    if last {
        for (j, i) in ids.into_iter().enumerate() {
            let carrier = flight[i].carrier;
            let owner = carrier.map_or(i, |c| c.0);
            let mut b = bodies[owner];
            let Some(goal) = b.target else {
                continue;
            };
            b.drift(end - flight[owner].at)?;
            let delta = wide::Point::from(goal.translation) - b.pose.translation.into();
            if j == 0 {
                relative = relative + delta;
            } else {
                relative = relative - delta;
            }
            let (a, q) = (goal.rotation, b.pose.rotation);
            let sign = if a.dot(q) < 0. { -1. } else { 1. };
            let chord = [
                a.x - q.x * sign,
                a.y - q.y * sign,
                a.z - q.z * sign,
                a.w - q.w * sign,
            ]
            .into_iter()
            .map(|x| f64::from(x) * f64::from(x))
            .sum::<f64>()
            .sqrt();
            angular +=
                2. * chord * (f64::from(reach[j]) + carrier.map_or(0., |c| c.1.offset.length()));
        }
    }
    Ok(move |n| -wide::lower(-(relative.dot(wide_vector(n)).max(0.) + angular)))
}

/// Place both roots at the same absolute substep time.
pub(super) fn pair_at(
    d: &Derived,
    b: &[Body],
    flight: &[Flight],
    ids: [usize; 2],
    turns: [f32; 2],
    t: f32,
) -> Result<[Body; 2], StepError> {
    Ok([
        at_time(d, b, flight, (ids[0], turns[0]), t)?.0,
        at_time(d, b, flight, (ids[1], turns[1]), t)?.0,
    ])
}

/// Linear closing faster than both angular support speeds makes the unrounded
/// gap monotone. Only the terminal rounding band can contain a smaller placed
/// gap. Check those represented instants directly on the same authored plane.
pub(super) fn prescribed_end(
    shape: [(&Proxy, usize); 2],
    n: V,
    (depth, error): (f32, f32),
    (from, end, last): (f32, f32, bool),
    at: impl Fn(f32) -> Result<[Body; 2], StepError>,
    #[cfg(test)] work: &mut u64,
) -> Result<bool, StepError> {
    let gap = |[a, b]: [Body; 2]| {
        shape[0]
            .0
            .support_plane(shape[0].1, &a, a.pose.translation, -n)
            + shape[1]
                .0
                .support_plane(shape[1].1, &b, a.pose.translation, n)
            + f64::from(depth)
    };
    if !error.is_finite() {
        return Ok(false);
    }
    let terminal = at(end)?;
    if last
        && gap(terminal.map(|mut b| {
            b.pose = b.target.unwrap_or(b.pose);
            b
        })) < 0.
    {
        return Ok(false);
    }
    let mut room = gap(terminal);
    let mut clock = end.to_bits();
    let first = from.to_bits();
    let limit = clock.saturating_sub(u32::from(u16::MAX)).max(first);
    if room >= 0.
        && room < f64::from(error)
        && first < limit
        && gap(at(f32::from_bits(limit))?) < f64::from(error)
    {
        return Ok(false);
    }
    loop {
        #[cfg(test)]
        {
            *work += 1;
        }
        if !room.is_finite() || room < 0. {
            return Ok(false);
        }
        if room >= f64::from(error) || clock == first {
            return Ok(true);
        }
        if clock <= limit {
            return Ok(false);
        }
        clock -= 1;
        room = gap(at(f32::from_bits(clock))?);
    }
}

/// Convert a certified absolute endpoint back to a distance advance.
/// The search adds its own elapsed time before the scheduler adds its clock.
fn grant(clock: f32, elapsed: f32, endpoint: f32) -> f32 {
    let dt = endpoint - (clock + elapsed);
    if clock + (elapsed + dt) <= endpoint {
        return dt.max(0.);
    }
    let end = wide::lower(f64::from(endpoint) - f64::from(clock));
    wide::lower(f64::from(end) - f64::from(elapsed)).max(0.)
}

#[test]
fn an_inner_advance_cannot_round_past_its_last_safe_clock() {
    let (clock, elapsed, end) = (
        f32::from_bits(0x3100004d),
        f32::from_bits(0x31818e8e),
        f32::from_bits(0x31c18eb5),
    );
    assert!(clock + (elapsed + (end - (clock + elapsed))) > end);
    assert!(clock + (elapsed + grant(clock, elapsed, end)) <= end);
}

/// Over a short turn, bound each rounded root translation between its two
/// actual endpoints. Choose a fresh fixed support plane in each time cell.
/// Centred roots have monotone translation independent of the rotation.
/// `depth` is the pair's resting allowance, the least of the slop and each
/// solid's inscribed radius less a slide's reserve: a cell's normal may be
/// the reverse of the start's, and a start gap on it is admitted by no more
/// than the pair may rest at (LLP 1188 D4).
#[allow(clippy::too_many_arguments)]
pub(super) fn turning_cells(
    parts: [(&Proxy, usize); 2],
    initial: [Body; 2],
    first: V,
    (clock, elapsed, end): (f32, f32, f32),
    speed: f32,
    radius: f32,
    depth: f32,
    snap: impl Fn(V) -> f32,
    at: impl Fn(f32) -> Result<[Body; 2], StepError>,
) -> Result<f32, StepError> {
    let from = clock + elapsed;
    let certify = |a: [Body; 2], z: [Body; 2], dt: f32| {
        let mut local = z;
        for x in &mut local {
            x.pose.translation -= z[0].pose.translation;
            x.p = x.origin();
        }
        let pa = parts[0].0.parts.placed(&local[0]);
        let pz = parts[1].0.parts.placed(&local[1]);
        let n = pa
            .part(parts[0].1)
            .separating_axis(&pz.part(parts[1].1), first);
        if n == V::ZERO {
            return (false, f64::NEG_INFINITY, f64::NEG_INFINITY);
        }
        let gap = |q: &[Body; 2]| {
            let origin = q[0].pose.translation;
            parts[0].0.support_plane(parts[0].1, &q[0], origin, -n)
                + parts[1].0.support_plane(parts[1].1, &q[1], origin, n)
        };
        let start_gap = gap(&a);
        let mut room =
            start_gap + f64::from(depth - snap(n) - speed * dt - 32. * f32::EPSILON * radius);
        for j in 0..2 {
            let dir = if j == 0 { -n } else { n };
            let delta = wide_vector(z[j].origin()) - wide_vector(a[j].origin());
            for (d, v) in delta.0.into_iter().zip(wide_vector(dir).0) {
                room += (d * v).min(0.);
            }
        }
        (room >= 0., gap(&z), start_gap)
    };
    let mut lo = from;
    let mut a = initial;
    for i in 1..=64 {
        let hi = if i == 64 {
            end
        } else {
            from + (end - from) * (i as f32 / 64.)
        };
        let z = at(hi)?;
        let (safe, endpoint, _) = certify(a, z, hi - lo);
        if !safe {
            let mut good = lo;
            let mut bad = hi;
            for _ in 0..31 {
                let mid = f32::from_bits(good.to_bits() + (bad.to_bits() - good.to_bits()) / 2);
                if mid == good || mid == bad {
                    break;
                }
                if certify(a, at(mid)?, mid - lo).0 {
                    good = mid;
                } else {
                    bad = mid;
                }
            }
            // No represented time lies between these clocks. Rebind the
            // actual finite parts at the next placement before freezing a
            // whole coordinate cell short of a surface.
            if bad < end && good.next_up() == bad {
                let (_, gap, start) = certify(at(good)?, at(bad)?, 0.);
                if start > f64::from(depth) && (-f64::from(depth)..=f64::from(depth)).contains(&gap)
                {
                    good = bad;
                }
            }
            return Ok(grant(clock, elapsed, good));
        }
        if endpoint <= 0. && lo > from {
            return Ok(grant(clock, elapsed, hi));
        }
        a = z;
        lo = hi;
    }
    Ok(f32::INFINITY)
}

/// A translating carrier places its load on a corner of the grid around
/// the owner's root plus the fixed world offset. Either corner is enclosed.
#[allow(clippy::type_complexity)]
pub(super) fn straight_roots<'a>(
    b: &'a [Body],
    flight: &'a [Flight],
    ids: [usize; 2],
    velocity: [V; 2],
    start: [V; 2],
) -> Option<[(&'a Body, &'a Flight, V, V, Option<wide::Point>); 2]> {
    let root = |j: usize| {
        let (i, offset) = match flight[ids[j]].carrier {
            Some((owner, anchor)) if anchor.translating => (owner, Some(anchor.offset)),
            Some(_) => return None,
            None => (ids[j], None),
        };
        Some((&b[i], &flight[i], velocity[j], start[j], offset))
    };
    Some([root(0)?, root(1)?])
}

/// Each coordinate of a rounded, nonturning translation is monotone.
/// Use its actual endpoint range when a world-coordinate ulp consumes the
/// gap. The per-coordinate minima enclose every intervening placement.
pub(super) fn straight_advance(
    roots: [(&Body, &super::Flight, V, V, Option<wide::Point>); 2],
    n: V,
    (sigma, terminal): (f32, f32),
    (clock, elapsed, end): (f32, f32, f32),
) -> f32 {
    let from = clock + elapsed;
    let ranges = [0, 1].map(|j| {
        let (body, f, v, start, carry) = roots[j];
        let normal = if j == 0 { -n } else { n };
        let offset = body.centre_offset();
        let discrete =
            !f.clamped && offset != V::ZERO && body.rigid.ccd_mode & !NO_SLEEP != CcdMode::SWEPT;
        let place = move |h: f32| {
            let source = if !discrete {
                body.origin() + v * h
            } else if body.target.is_some() {
                (((body.p - offset) + v * h) + offset) - offset
            } else {
                (body.p + v * h) - offset
            };
            if let Some(offset) = carry {
                let ideal = wide_vector(source) + offset;
                let dir = wide_vector(normal);
                narrow_vector(wide::Point(std::array::from_fn(|k| {
                    f64::from(if dir.0[k] >= 0. {
                        wide::lower(ideal.0[k])
                    } else {
                        -wide::lower(-ideal.0[k])
                    })
                })))
            } else {
                source
            }
        };
        let first = if from <= f.at || carry.is_some() {
            place((from - f.at).max(0.))
        } else {
            start
        };
        (place, first, start, f.at)
    });
    let interval = |lo: f32, hi: f32| {
        let mut room = f64::from(sigma);
        for (j, (place, first, start, at)) in ranges.iter().enumerate() {
            let a = if lo == from {
                *first
            } else {
                place((lo - at).max(0.))
            };
            let b = place((hi - at).max(0.));
            let normal = if j == 0 { -n } else { n };
            for i in 0..array(a).len() {
                let delta =
                    |v| (f64::from(v) - f64::from(array(*start)[i])) * f64::from(array(normal)[i]);
                let movement = delta(array(a)[i]).min(delta(array(b)[i]));
                room += if lo == from {
                    movement.min(0.)
                } else {
                    movement
                };
            }
        }
        room
    };
    // A target snap is a single terminal placement. It cannot shorten a
    // certified prefix before the last clock. At adjacent clocks the only
    // represented placements are the two endpoints, including a simultaneous
    // jump of two bodies onto their next coordinates.
    let certified = |lo: f32, hi: f32| {
        let charge = if hi == end { f64::from(terminal) } else { 0. };
        interval(lo, hi) >= charge
            || lo.next_up() >= hi && interval(lo, lo) >= 0. && interval(hi, hi) >= charge
    };
    let mut pending = [end; 33];
    let mut len = 1;
    let mut lo = from;
    for _ in 0..512 {
        if len == 0 {
            return f32::INFINITY;
        }
        len -= 1;
        let hi = pending[len];
        if certified(lo, hi) {
            lo = hi;
            continue;
        }
        if lo.next_up() >= hi {
            break;
        }
        // Halving positive float ordinals reaches adjacent clocks in 31
        // divisions. Search left first, retaining only the right endpoints.
        let mid = f32::from_bits(lo.to_bits() + (hi.to_bits() - lo.to_bits()) / 2);
        pending[len] = hi;
        pending[len + 1] = mid;
        len += 2;
    }
    grant(clock, elapsed, lo)
}

impl Drift {
    pub(crate) fn approach(a: &Proxy, i: usize, b: &Proxy, j: usize, prior: V) -> V {
        if prior != V::ZERO {
            let (p, q) = (a.placed.part(i), b.placed.part(j));
            for (face, other) in [(&p, &q), (&q, &p)] {
                if face.front().is_some() && face.face_height(other) < 0. && !face.covers(other) {
                    return V::ZERO;
                }
            }
        }
        prior
    }

    /// Keep the accepted front in the saved pair while a centre is behind
    /// its plane and the finite footprint still covers the face.
    pub(crate) fn retained_faces(
        &self,
        d: &Derived,
        ground: &impl crate::ground::Ground,
        b: &[Body],
        mut keep: impl FnMut(ManifoldKey, V),
    ) {
        for &(k, ids, _, prior, _) in &self.sweeps {
            if !ground.persistent(k) {
                continue;
            }
            let ([a, z], local) = ground.shapes(d, k);
            for (face, i, body, j, fi, bi, sign) in [
                (
                    a,
                    local.low_subshape,
                    z,
                    local.high_subshape,
                    ids[0],
                    ids[1],
                    1.,
                ),
                (
                    z,
                    local.high_subshape,
                    a,
                    local.low_subshape,
                    ids[1],
                    ids[0],
                    -1.,
                ),
            ] {
                let start = face.placed.part(i as usize);
                let Some(n) = start.front() else { continue };
                if prior.dot(n * sign) <= 0.
                    && start.face_height(&body.placed.part(j as usize)) < 0.
                {
                    continue;
                }
                let fp = face.parts.placed(&b[fi]);
                let op = body.parts.placed(&b[bi]);
                let f = fp.part(i as usize);
                let o = op.part(j as usize);
                if f.face_height(&o) < 0. && f.covers(&o) {
                    keep(ground.logical(k), f.front().unwrap() * sign);
                }
            }
        }
    }

    pub(super) fn stage_path(
        paths: &mut Vec<(u32, Aabb)>,
        d: &Derived,
        body: &Body,
        h: f32,
    ) -> Result<(), StepError> {
        body.check_sweep_domain(h, f32::INFINITY)?;
        // Drift owns the refusal for an unrepresentable trajectory.
        let Some((travel, angle)) = displacement(body, h) else {
            return Ok(());
        };
        #[cfg(test)]
        d.visit(1);
        for id in d.family(body.id.index) {
            #[cfg(test)]
            d.visit(1);
            let Some(p) = d.get(id).filter(|p| p.collider.is_some()) else {
                continue;
            };
            if body.p == p.body.p && body.rot == p.body.rot && travel == Vec3::ZERO && angle == 0. {
                continue;
            }
            let margin = p.body.radius * angle.min(2.);
            let start = if body.p == p.body.p && body.rot == p.body.rot {
                p.placed.bounds(margin)
            } else {
                p.parts.placed(body).bounds(margin)
            };
            let path = Aabb {
                min: start.min + Vec3::new(travel.x.min(0.), travel.y.min(0.), travel.z.min(0.)),
                max: start.max + Vec3::new(travel.x.max(0.), travel.y.max(0.), travel.z.max(0.)),
            };
            if !p.bound.contains(&path) {
                paths.push((id, path));
            }
        }
        Ok(())
    }

    pub(super) fn gather_paths(&mut self, w: &World, d: &Derived) {
        let swept = |p: &Proxy, q: &Proxy| {
            (p.body.rigid.ccd_mode | q.body.rigid.ccd_mode) & !NO_SLEEP == CcdMode::SWEPT
        };
        // Ordered by the bound's lowest X, then by collider and the rest of
        // the bound: a total order, so every sort gives the same list.
        sort_by(&mut self.changed_paths, |a, b| {
            #[cfg(test)]
            d.visit(1);
            let rest = |bound: &Aabb| {
                [
                    bound.min.y,
                    bound.min.z,
                    bound.max.x,
                    bound.max.y,
                    bound.max.z,
                ]
            };
            let (x, y) = (rest(&a.1), rest(&b.1));
            let order = a.1.min.x.total_cmp(&b.1.min.x).then(a.0.cmp(&b.0));
            (0..5)
                .fold(order, |o, i| o.then(x[i].total_cmp(&y[i])))
                .is_lt()
        });
        for (i, &(id, path)) in self.changed_paths.iter().enumerate() {
            let p = d.get(id).unwrap();
            query_path(w, d, path, |other| {
                #[cfg(test)]
                d.visit(1);
                if d.get(other).is_some_and(|q| swept(p, q)) {
                    self.discovered.extend(d.candidate(p, other, path));
                }
            });
            for &(other, bound) in &self.changed_paths[i + 1..] {
                #[cfg(test)]
                d.visit(1);
                if bound.min.x > path.max.x {
                    break;
                }
                let q = d.get(other).unwrap();
                if p.body.id != q.body.id && path.intersects(&bound) && p.allows(q) && swept(p, q) {
                    // Distinct bodies have distinct colliders. A refusal
                    // formatted here would link a second copy of its text.
                    let pair = Pair::new(p.id, q.id).unwrap_or_else(|_| unreachable!());
                    self.discovered.push(pair);
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
// 524288.375 is exact in binary32: the lint counts its decimal digits.
#[allow(clippy::excessive_precision)]
fn coincident_grid_jumps_and_a_terminal_snap_have_separate_clocks() {
    let bodies = [524288., 524288.375].map(|x| {
        let mut b = Body {
            pose: Pose {
                translation: Vec3::X * x,
                ..Pose::IDENTITY
            },
            ..Body::default()
        };
        b.sync();
        b
    });
    let f = Flight::default();
    let roots = bodies
        .each_ref()
        .map(|b| (b, &f, V::X * 0.125, b.origin(), None));
    assert_eq!(
        straight_advance(roots, V::X, (0.005, 0.), (0., 0., 1.)),
        f32::INFINITY
    );
    assert_eq!(
        straight_advance(roots, V::X, (0.005, 0.0625), (0., 0., 1.)),
        1.0f32.next_down()
    );
}

#[cfg(test)]
#[test]
fn first_rounded_centre_placement_is_inside_the_straight_bound() {
    let mut moving = Body {
        pose: Pose {
            translation: Vec3::X * 1.875,
            ..Pose::IDENTITY
        },
        ..Body::default()
    };
    moving.mass.local_centre[0] = 4_194_304.;
    moving.sync();
    let mut fixed = Body {
        pose: Pose::IDENTITY,
        ..Body::default()
    };
    fixed.sync();
    let f = super::Flight::default();
    let roots = [
        (&moving, &f, V::ZERO, moving.origin(), None),
        (&fixed, &f, V::ZERO, fixed.origin(), None),
    ];
    let time = straight_advance(roots, V::X, (0.0625, 0.), (0., 0., 1.));
    let start = moving.origin();
    moving.drift(1.).unwrap();
    assert!(moving.origin().x - start.x > 0.0625);
    assert_eq!(time, 0.);
}

#[test]
fn a_column_shares_the_floor_impulse_across_its_active_planes() {
    let mut bodies = vec![Body::default(); 33];
    let mut flight = vec![Flight::default(); bodies.len()];
    for k in 1..bodies.len() {
        bodies[k].rigid.motion_kind = MotionKind::DYNAMIC;
        bodies[k].mass.inv_mass = 1. / k as f32;
        bodies[k].v = V::X * k as f32 - V::Y;
        if k > 1 {
            flight[k].planes[0] = (-V::Y, k - 1);
            flight[k].plane_count = 1;
        }
        if k + 1 < bodies.len() {
            let slot = flight[k].plane_count;
            flight[k].planes[slot] = (V::Y, k + 1);
            flight[k].plane_count += 1;
        }
    }
    let mut rest = vec![];
    let pair = clamp_velocity(&bodies, &flight, [0, 1], V::Y, &mut rest).unwrap();
    assert_eq!(rest.len(), bodies.len() - 2);
    for (id, v) in rest.into_iter().chain([(1, pair[1])]) {
        assert!((v - V::X * id as f32).length() < 1e-6);
    }
}

#[test]
fn clamp_law_accepts_the_full_range_of_positive_inverse_masses() {
    for inverse in [f32::MAX, f32::from_bits(1)] {
        let mut bodies = [Body::default(); 2];
        for (b, v) in bodies.iter_mut().zip([V::X, -V::X]) {
            b.rigid.motion_kind = MotionKind::DYNAMIC;
            b.mass.inv_mass = inverse;
            b.v = v + V::Y;
        }
        let answer = clamp_velocity(&bodies, &[Flight::default(); 2], [0, 1], V::X, &mut vec![]);
        assert!(answer
            .unwrap()
            .into_iter()
            .all(|v| (v - V::Y).length() < 1e-6));
    }
}

#[test]
fn clamp_law_tangential_speed_does_not_hide_a_closing_rate() {
    let mut bodies = [Body::default(); 2];
    for (body, sign) in bodies.iter_mut().zip([1., -1.]) {
        body.rigid.motion_kind = MotionKind::DYNAMIC;
        body.mass.inv_mass = 1.;
        body.v = (V::X * f32::MAX + V::Y) * sign;
    }
    let got = clamp_velocity(&bodies, &[Flight::default(); 2], [0, 1], V::Y, &mut vec![]).unwrap();
    for (v, body) in got.into_iter().zip(bodies) {
        assert_eq!(v.x, body.v.x);
        assert!(v.y.abs() < 1e-6);
    }
}

#[test]
fn clamp_law_dependent_planes_at_speed() {
    let n = V::X * 0.6 + V::Y * 0.8;
    for speed in [1., 18., 1048576.] {
        for ulps in -16..=16 {
            let mut bodies = [Body::default(); 4];
            bodies[0].rigid.motion_kind = MotionKind::DYNAMIC;
            bodies[0].mass.inv_mass = 1.;
            bodies[0].v = -V::X * speed
                + V::Y * f32::from_bits((f32::to_bits(speed * 0.75) as i32 + ulps) as u32);
            let mut flights = [Flight::default(); 4];
            flights[0].planes[..2].copy_from_slice(&[(n, 1), (-n, 2)]);
            flights[0].plane_count = 2;
            let pair = clamp_velocity(&bodies, &flights, [0, 3], -n, &mut vec![])
                .unwrap_or_else(|| panic!("speed {speed}, ulps {ulps}"));
            assert!((pair[0] - bodies[0].v).length() < speed * 3e-5);
        }
    }
}

#[test]
fn clamp_law_a_carried_partner_supplies_its_rate() {
    let mut bodies = [Body::default(); 4];
    let mut flights = [Flight::default(); 4];
    for i in [0, 1] {
        bodies[i].rigid.motion_kind = MotionKind::DYNAMIC;
        bodies[i].mass.inv_mass = 1.;
    }
    bodies[0].v = V::X - V::Y;
    bodies[1].v = -V::X;
    bodies[2].prescribed_linear = -V::X;
    flights[0].planes[0] = (V::X, 1);
    flights[0].plane_count = 1;
    flights[1].clamped = true;
    flights[1].carrier = Some((
        2,
        wide::Anchor::new(Pose::IDENTITY, Pose::IDENTITY, 0., true, true),
    ));
    let answer = clamp_velocity(&bodies, &flights, [0, 3], -V::Y, &mut vec![]).unwrap();
    assert_eq!(answer[0], -V::X);
}

#[test]
fn clamp_law_tighter_dependent_plane_releases_the_old_multiplier() {
    let axis = wide_vector(V::Y);
    let origin = [axis * 3., axis * 2., axis];
    let planes = [1, 2].map(|i| Plane {
        ends: [0, i],
        normal: axis,
    });
    let out = nearest(&origin, &planes, &[1., 0., 0.]).unwrap();
    assert_eq!(out[0], axis);
}

#[test]
fn clamp_law_large_loaded_pile_with_one_hold() {
    const COUNT: usize = 64;
    let mut bodies = vec![Body::default(); COUNT];
    let mut rows = Vec::new();
    for (i, body) in bodies.iter_mut().enumerate() {
        if i == 0 {
            continue;
        }
        body.rigid.motion_kind = MotionKind::DYNAMIC;
        body.mass.inv_mass = 1.;
        body.v = V::X - V::Y * i as f32;
        rows.push(Row {
            ids: [i - 1, i],
            n: V::Y,
            swept: true,
            count: 1,
            ..Default::default()
        });
    }
    let mut drift = Drift::default();
    drift
        .sweeps
        .push((rows[0].key, [0, 1], 0., V::Y, Support::Manifold));
    drift.flight.resize(COUNT, Flight::default());
    drift.flight[1].clamped = true;
    drift.flight[1].projected = true;
    let residual = |b: &[Body]| {
        b[1..]
            .iter()
            .map(|body| (body.v - V::X).length())
            .fold(0., f32::max)
    };
    // Omitting the loaded relaxation leaves every upper contact closing.
    assert_eq!(residual(&bodies), (COUNT - 1) as f32);
    let clock = std::time::Instant::now();
    drift.relax_held_supports(&mut bodies, &rows, |k| k, |_| true);
    println!(
        "{COUNT} bodies, {} loaded rows, one hold: {:?}",
        rows.len(),
        clock.elapsed()
    );
    assert!(residual(&bodies) < 1e-5);
}
