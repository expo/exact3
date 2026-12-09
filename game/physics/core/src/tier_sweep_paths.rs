//! The changed trajectories of one substep, including those an impact
//! adds. The step replays any pair these bounds discover before publication.
use super::*;

#[path = "tier_sweep_paths_clamp.rs"]
mod clamp;
#[cfg(test)]
#[path = "tier_sweep_paths_tests.rs"]
mod tests;

pub(super) use clamp::{contact_response, Loads};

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
