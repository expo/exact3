use super::*;
use exact_game_spatial::Aabb;
#[path = "../../core/src/tier_sweep_paths.rs"]
mod paths;
pub(crate) use paths::Support;
#[cfg(test)]
#[path = "../../core/tests/shared/sweep_audit.rs"]
mod audit;

#[cfg(test)]
fn audit_spin(v: &Body) -> wide::Point {
    wide::Point([0., 0., f64::from(v.spin)])
}

fn carrier_rate(c: &Body, at: V) -> V {
    c.prescribed_linear + tangent_2d(at - c.origin()) * c.spin
}

fn displacement(body: &Body, h: f32) -> Option<(Vec3, f32)> {
    let v = body.v * h;
    check_vec2(body.p + v).ok()?;
    Some((space(v), body.spin.abs() * h))
}
fn query_path(w: &World, d: &Derived, path: Aabb, mut hit: impl FnMut(u32)) {
    d.grid.query(w, path, |e| hit(e.index));
}

fn wide_vector(v: V) -> wide::Point {
    space(v).into()
}
fn narrow_vector(p: wide::Point) -> V {
    xy(p.to_vec())
}

#[derive(Clone, Copy)]
struct Hit(V, Axis, f32, [V; 2]);
#[derive(Clone, Copy)]
enum Event {
    Impact(Hit),
    Clamp(V),
}

#[derive(Clone, Copy, Default)]
struct Flight {
    at: f32,
    advances: u32,
    clamped: bool,
    fixed_by: Option<usize>,
    projected: bool,
    projected_at: f32,
    planes: [(V, usize); 3],
    plane_count: usize,
    normal: V,
    anchor: Option<ManifoldKey>,
    /// A body clamped against a prescribed blocker rides in that blocker's
    /// frame: its slot, and the body's centre and rotation relative to it.
    carrier: Option<(usize, wide::Anchor)>,
}

/// Development-only counts of sweep work: searches, distance evaluations and
/// transformed vertices. Empty outside tests.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct SweepWork {
    #[cfg(test)]
    pub counts: [u64; 3],
    /// Seed: place a whole chain for each segment's search.
    #[cfg(test)]
    pub whole_chain_seed: bool,
    #[cfg(test)]
    pub hold_turning_seed: bool,
    /// Seed: a core that does not turn has no reach in the other's frame.
    #[cfg(test)]
    pub zero_reach_seed: bool,
    /// Seed: a solid pair advances on its clipped gap alone.
    #[cfg(test)]
    pub clipped_gap_seed: bool,
}
impl SweepWork {
    #[inline]
    fn count(&mut self, _search: u64, _distance: u64, _vertices: u64) {
        #[cfg(test)]
        {
            self.counts[0] += _search;
            self.counts[1] += _distance;
            self.counts[2] += _vertices;
        }
    }
}

#[cfg(any(test, physics_sweep_progress))]
impl Body {
    fn unconstrained(&mut self, h: f32, _flight: Flight) -> Result<(), StepError> {
        self.drift(h)
    }
}

/// Place the attached root in the moving frame at the shared clock.
fn carry(body: &mut Body, carrier: &Body, anchor: wide::Anchor, t: f32) -> Result<(), StepError> {
    if anchor.round && t > anchor.at {
        body.drift(t - anchor.at)?;
    } else if !anchor.round {
        body.pose.rotation = canonical_quat(anchor.orientation(carrier.pose.rotation))?;
        body.rot = basis(orthonormal(body.pose.rotation));
        body.spin = carrier.spin;
    }
    body.pose.translation = check_vec3(anchor.position(carrier.pose))?;
    body.p = xy(body.pose.translation) + body.centre_offset();
    body.v = carrier_rate(carrier, body.p);
    Ok(())
}

/// A body at absolute substep time `t`, with the velocity and angular radius
/// that bound its points' speed from then on.
fn at_time(
    _d: &Derived,
    b: &[Body],
    flight: &[Flight],
    (i, turn): (usize, f32),
    t: f32,
) -> Result<(Body, V, f32), StepError> {
    let mut body = b[i];
    let f = flight[i];
    if let Some((y, anchor)) = f.carrier {
        let mut c = b[y];
        if t > flight[y].at {
            c.drift(t - flight[y].at)?;
        }
        carry(&mut body, &c, anchor, t)?;
        let arm = anchor.offset.length() as f32 + body.centre_offset().length();
        body.mass.inv_mass = 0.;
        body.mass.inv_inertia = 0.;
        let (v, r) = c.sweep_motion(turn + arm);
        return Ok((body, v, r));
    }
    if f.clamped {
        body.v = V::ZERO;
        body.spin = 0.;
        body.mass.inv_mass = 0.;
        body.mass.inv_inertia = 0.;
    } else if t > f.at {
        body.drift(t - f.at)?;
    }
    let (v, r) = body.sweep_motion(turn);
    Ok((body, v, r))
}

mod search;
use search::search;

#[cfg(physics_sweep_progress)]
#[path = "../../core/tests/shared/clearance.rs"]
pub(crate) mod clearance;
#[derive(Default)]
pub(crate) struct Drift {
    #[cfg(physics_sweep_progress)]
    pub(crate) progress: clearance::Progress,
    #[cfg(test)]
    pub(crate) audit: audit::Audit,
    #[cfg(test)]
    pub(crate) fault: crate::support_tests::SupportFault,
    pub sweeps: Vec<Sweep>,
    pub impacts: Vec<Impact>,
    pub discovered: Vec<Pair>,
    pub clamped: u64,
    #[cfg(test)]
    pub(crate) phase_sweep: u64,
    #[cfg(test)]
    pub(crate) repeat_distance: bool,
    pub work: SweepWork,
    /// Seed: a step that reads the first body in the world's delivery order.
    #[cfg(test)]
    pub delivery_seed: bool,
    /// Impacts the last commit did not publish past `max_impacts`.
    pub(crate) over_capacity: u64,
    /// Every swept response of the attempt, struck or not, for the corpus.
    #[cfg(test)]
    pub(crate) responses: Vec<Impact>,
    /// Where a step is watched for pushes, the pairs a swept response gave a
    /// positive normal impulse, published or not.
    pub(crate) pushed: Option<Vec<ManifoldKey>>,
    flight: Vec<Flight>,
    loads: paths::Loads,
    pub(super) changed_paths: Vec<(u32, Aabb)>,
    /// The pairs the advance budget ended before certifying in this step,
    /// a substep's own after those of the substeps before it (LLP 1188 D4),
    /// and the count of distinct pairs over the attempt.
    uncertified: Vec<ManifoldKey>,
    pub(crate) uncertified_prescribed: u64,
}
impl Drift {
    #[cfg(test)]
    pub(crate) fn held_bytes(&self) -> usize {
        use crate::work_laws::bytes;
        bytes(&self.sweeps)
            + bytes(&self.impacts)
            + bytes(&self.discovered)
            + bytes(&self.flight)
            + self.loads.held_bytes()
            + bytes(&self.changed_paths)
            + bytes(&self.uncertified)
    }
    pub fn drift(
        &mut self,
        b: &mut [Body],
        (w, d, ground): (&World, &Derived, &impl ground::Ground),
        sub: u32,
        c: PhysicsConfig,
        l: Limits,
    ) -> Result<(), StepError> {
        let h = c.dt / c.substeps as f32;
        if sub == 0 {
            self.uncertified.clear();
        }
        #[cfg(test)]
        if self.delivery_seed {
            let mut first = None;
            w.query::<&RigidBody2D>().for_each_entity(|e, _| {
                first.get_or_insert(e.index);
            });
            if let Some(body) = b.iter_mut().find(|body| Some(body.id.index) == first) {
                body.v.x += 1e-3;
            }
        }
        self.changed_paths.clear();
        if d.swept_colliders != 0 || ground.swept() {
            for body in b.iter().filter(|b| b.dynamic()) {
                Self::stage_path(&mut self.changed_paths, d, body, h)?;
            }
        }
        #[cfg(test)]
        {
            self.audit.counts[0] += 1;
        }
        if self.sweeps.is_empty() {
            #[cfg(test)]
            if self.audit.observing() {
                self.audit.interval(d, b, &[], 0., h);
            }
            for body in b.iter_mut() {
                body.drift(h)?;
            }
        } else {
            self.sweep(b, (d, ground), (sub, h), c, l)?;
        }
        self.gather_paths(w, d);
        Ok(())
    }

    /// The swept event loop, kept out of line so a step without sweeps stays small.
    #[inline(never)]
    fn sweep(
        &mut self,
        b: &mut [Body],
        (d, ground): (&Derived, &impl ground::Ground),
        (sub, h): (u32, f32),
        c: PhysicsConfig,
        l: Limits,
    ) -> Result<(), StepError> {
        let mut clock = 0.;
        // A pair is left out of the rest of the substep it is reported in.
        let fresh = self.uncertified.len();
        let flight = &mut self.flight;
        flight.clear();
        flight.resize(b.len(), Flight::default());

        #[cfg(test)]
        let mut iterations = 0;
        #[cfg(test)]
        let mut shortest_recheck = f64::from(h);
        #[cfg(test)]
        let dynamic = b.iter().filter(|body| body.dynamic()).count() as u64;
        // Hits that fall exactly at the substep's end are drained too, in key
        // order; a clamp there has no remainder to hold.
        while clock <= h {
            let remaining = h - clock;
            #[cfg(test)]
            {
                iterations += 1;
                super::geometry_corpus::assert_clamp_iterations(
                    iterations,
                    dynamic,
                    self.sweeps.len() as u64,
                    l.max_ccd_advances,
                    h,
                    shortest_recheck,
                );
            }
            let mut first: Option<(f32, Event, &mut Sweep, u32)> = None;
            for sweep in &mut self.sweeps {
                #[cfg(test)]
                {
                    self.phase_sweep += 1;
                }
                let ids = sweep.1;
                let writable = ids
                    .into_iter()
                    .any(|i| b[i].dynamic() && !flight[i].clamped);
                // Attachment stops relative translation and turning (D4):
                // a carried root keeps every part's place on its carrier.
                let carried = |[i, j]: [usize; 2]| flight[i].carrier.is_some_and(|c| c.0 == j);
                if !writable
                    && (self.uncertified[fresh..].contains(&sweep.0)
                        || ids.into_iter().any(|i| flight[i].anchor == Some(sweep.0))
                        || carried(ids)
                        || carried([ids[1], ids[0]])
                        || !ids
                            .into_iter()
                            .any(|i| flight[i].carrier.is_some() || b[i].moving_prescription()))
                {
                    continue;
                }
                let cap = l.max_ccd_advances - flight[ids[0]].advances.max(flight[ids[1]].advances);
                if let Some((t, hit, count)) = search(
                    (b, flight),
                    sweep,
                    (d, ground),
                    (clock, remaining, c, sub + 1 == c.substeps),
                    cap,
                    &mut self.work,
                    #[cfg(test)]
                    self.fault,
                    #[cfg(test)]
                    (
                        &mut self.phase_sweep,
                        self.repeat_distance,
                        &mut self.audit.counts,
                    ),
                )? {
                    if !writable && t >= remaining {
                        continue;
                    }
                    if first.as_ref().is_none_or(|&(best, ..)| t < best) {
                        first = Some((t, hit, sweep, count));
                    }
                }
            }
            #[cfg(physics_sweep_progress)]
            self.progress.interval(
                sub.into(),
                d,
                b,
                flight,
                clock,
                first.as_ref().map_or(h, |f| (clock + f.0).min(h)),
                c.slop,
            );
            #[cfg(test)]
            self.audit.interval(
                d,
                b,
                flight,
                clock,
                first.as_ref().map_or(h, |f| (clock + f.0).min(h)),
            );
            let Some((dt, hit, sweep, count)) = first else {
                break;
            };
            let (key, ids, restitution, ..) = *sweep;
            let (proxies, local) = ground.shapes(d, key);
            if remaining == 0. && matches!(hit, Event::Clamp(_)) {
                break;
            }
            // An interval ending on a conservative bound may leave the
            // material separated along another axis. Revisit that placement
            // before imposing a constraint; retain the original drift arc.
            let next = (clock + dt).min(h);
            let spent = ids
                .into_iter()
                .all(|i| !b[i].dynamic() || flight[i].clamped)
                || flight[ids[0]].advances.max(flight[ids[1]].advances) + count
                    >= l.max_ccd_advances;
            let start = flight[ids[0]].at.max(flight[ids[1]].at);
            if matches!(hit, Event::Clamp(_))
                && next > clock
                && (next == h || !spent || paths::can_recheck(start, clock, next))
            {
                #[cfg(test)]
                if spent && next < h {
                    shortest_recheck = shortest_recheck.min(f64::from(next) - f64::from(clock));
                }
                clock = next;
                for i in ids {
                    if b[i].dynamic() && !flight[i].clamped {
                        flight[i].advances += count;
                    }
                }
                continue;
            }
            #[cfg(test)]
            if next < h && matches!(hit, Event::Clamp(_)) {
                self.audit.adjacent(d, b, flight, ids, next)?;
            }
            if !ids
                .into_iter()
                .any(|i| b[i].dynamic() && !flight[i].clamped)
            {
                // A cluster of free bodies stopped relative to one another
                // still has translation available under a moving press.
                let Some(i) = ids.into_iter().find(|&i| {
                    b[i].dynamic() && flight[i].fixed_by.is_none() && flight[i].carrier.is_none()
                }) else {
                    // No budget returns an error (D2): a prescribed pair the
                    // budget ends before certifying keeps its paths and is
                    // reported (D4). A squeeze is refused at any budget.
                    let used = flight[ids[0]].advances.max(flight[ids[1]].advances);
                    if count >= l.max_ccd_advances - used
                        && !b[ids[0]].dynamic()
                        && !b[ids[1]].dynamic()
                    {
                        if !self.uncertified.contains(&key) {
                            self.uncertified_prescribed += 1;
                        }
                        self.uncertified.push(key);
                        #[cfg(test)]
                        if let Some(record) = &mut self.audit.record {
                            record.uncertified(ids.map(|i| b[i].id.index));
                        }
                        continue;
                    }
                    return paths::refuse(b, flight, ids);
                };
                paths::release_cluster(flight, i, next);
            }
            clock = (clock + dt).min(h);
            let remaining = h - clock;
            for i in ids {
                if b[i].dynamic() && !flight[i].clamped {
                    let state = &mut flight[i];
                    if clock > state.at {
                        b[i].drift(clock - state.at)?;
                        state.at = clock;
                    }
                    state.advances += count;
                }
            }
            match hit {
                Event::Clamp(n) => {
                    #[cfg(test)]
                    self.audit
                        .clamps
                        .push(audit::Meeting::new(b, flight, ids, sub, clock / h, n));
                    let [i, j] = ids;
                    #[cfg(test)]
                    let incoming = self.audit.incoming(d, b, flight, clock)?;
                    let mobile = ids.map(|k| b[k].dynamic() && !flight[k].clamped);
                    let mut coupled = Vec::new();
                    let response =
                        paths::contact_response(d, b, flight, ids, n, clock, &mut coupled)?;
                    for (k, velocity) in coupled {
                        let state = &mut flight[k];
                        if clock > state.at {
                            b[k].drift(clock - state.at)?;
                            state.at = clock;
                        }
                        b[k].v = velocity;

                        Self::stage_path(&mut self.changed_paths, d, &b[k], remaining)?;
                    }
                    let redirect = ids.map(|k| {
                        flight[k].plane_count < 3
                            && (flight[k].anchor != Some(key)
                                || clock > flight[k].projected_at
                                    && (mobile == [true; 2]
                                        || flight[k].normal != n && flight[k].normal != -n))
                    });
                    if let Some(velocity) = response {
                        #[cfg(test)]
                        let before = ids.map(|i| (b[i].v, b[i].spin));
                        for (end, k) in ids.into_iter().enumerate() {
                            if mobile[end] {
                                b[k].v = velocity[end];
                                let part = proxies[end];
                                if part.parts.turn(vec2(b[k].mass.local_centre)) != 0. {
                                    b[k].spin = 0.;
                                }
                                if !redirect[end] {
                                    let partner = ids[1 - end];
                                    flight[k].fixed_by = flight[partner].fixed_by.or_else(|| {
                                        (!b[partner].dynamic() && !b[partner].moving_prescription())
                                            .then_some(partner)
                                    });
                                    flight[k].clamped = true;
                                    flight[k].projected = true;
                                    flight[k].anchor = None;
                                    continue;
                                }
                                let normal = if end == 0 { n } else { -n };
                                let at = flight[k].plane_count;
                                flight[k].planes[at] = (normal, ids[1 - end]);
                                flight[k].plane_count += 1;
                                flight[k].projected_at = clock;
                                flight[k].projected = true;
                                flight[k].normal = n;
                                flight[k].anchor = Some(key);

                                Self::stage_path(&mut self.changed_paths, d, &b[k], remaining)?;
                            }
                        }
                        #[cfg(test)]
                        if before != ids.map(|i| (b[i].v, b[i].spin)) {
                            self.audit.redirections.push((key, clock / h));
                        }
                        self.clamped = self
                            .clamped
                            .checked_add(1)
                            .ok_or(StepError::Overflow("clamped CCD"))?;
                        #[cfg(test)]
                        {
                            self.audit.motion(d, n, clock, incoming, ids, b, flight)?;
                            self.audit.counts[3] += 1;
                        }
                        continue;
                    }
                    for (end, (x, y)) in [(i, j), (j, i)].into_iter().enumerate() {
                        if b[x].dynamic() && !flight[x].clamped {
                            let part = proxies[end];
                            if part.parts.turn(vec2(b[x].mass.local_centre)) != 0. {
                                b[x].spin = 0.;
                            }
                            flight[x] = Flight {
                                at: clock,
                                planes: flight[x].planes,
                                plane_count: flight[x].plane_count,
                                advances: flight[x].advances,
                                fixed_by: flight[y].fixed_by.or_else(|| {
                                    (!b[y].dynamic() && b[y].target.is_none()).then_some(y)
                                }),
                                clamped: true,
                                ..Flight::default()
                            };
                            // A body clamped against a prescribed blocker, or against a body
                            // riding one, rides that blocker for the remainder; candidates
                            // along that path are found before its end is placed.
                            let carrier = if b[y].moving_prescription() {
                                Some(y)
                            } else {
                                flight[y].carrier.map(|c| c.0)
                            };
                            if let Some(y) = carrier {
                                let mut blocker = b[y];
                                if clock > flight[y].at {
                                    blocker.drift(clock - flight[y].at)?;
                                }
                                let round = d
                                    .family(b[x].id.index)
                                    .filter_map(|id| d.get(id))
                                    .filter(|p| p.collider.is_some())
                                    .all(|p| p.parts.turn(vec2(b[x].mass.local_centre)) == 0.);
                                let parts = [end, 1 - end].map(|e| {
                                    (
                                        proxies[e],
                                        [local.low_subshape, local.high_subshape][e] as usize,
                                    )
                                });
                                let other = at_time(d, b, flight, (ids[1 - end], 0.), clock)?.0;
                                let anchor = paths::attach(
                                    &blocker,
                                    &b[x],
                                    &other,
                                    parts,
                                    if end == 0 { -n } else { n },
                                    clock,
                                    round,
                                    c.slop,
                                );
                                flight[x].carrier = Some((y, anchor));
                                flight[x].anchor = Some(key);
                                if !round {
                                    b[x].spin = blocker.spin;
                                }
                                b[x].v = carrier_rate(&blocker, b[x].p);
                                let mut end = b[y];
                                end.drift(h - flight[y].at)?;
                                for id in d.family(b[x].id.index) {
                                    let p = d.get(id).unwrap();
                                    let radius = p.body.radius
                                        + (b[x].p - blocker.origin()).length()
                                        + b[x]
                                            .mass
                                            .local_centre
                                            .iter()
                                            .map(|s| s.abs())
                                            .sum::<f32>()
                                            * 2.;
                                    let path = bounds(&[blocker.origin(), end.origin()], radius);
                                    if !p.bound.contains(&path) {
                                        self.changed_paths.push((id, path));
                                    }
                                }
                            }
                        }
                    }
                    #[cfg(test)]
                    {
                        self.audit.motion(d, n, clock, incoming, ids, b, flight)?;
                        self.audit.counts[3] += 1;
                    }
                    self.clamped = self
                        .clamped
                        .checked_add(1)
                        .ok_or(StepError::Overflow("clamped CCD"))?;
                }
                Event::Impact(Hit(n, f, vn, raw)) => {
                    let k = f.diag.x;
                    let struck = paths::strikes(sweep.4, vn, c);
                    #[cfg(test)]
                    let struck =
                        struck || self.fault == crate::support_tests::SupportFault::EveryResponse;
                    sweep.4.respond(struck);
                    let bounce = f32::from(vn < -c.restitution_threshold) * restitution;
                    let impulse = check_finite(-(1. + bounce) * vn / k)?;
                    if let Some(pushed) = self.pushed.as_mut().filter(|_| impulse > 0.) {
                        pushed.push(key);
                    }
                    // An impact slower than the restitution threshold holds a
                    // body on a surface: it bounds friction by its impulse as
                    // a contact row does, the slip left after the normal
                    // impulse removed up to `mu` times that impulse. A faster
                    // impact is the normal solve alone.
                    let slow = vn >= -c.restitution_threshold;
                    let [i, j] = ids;
                    let mut x = at_time(d, b, flight, (i, 0.), clock)?.0;
                    let mut y = at_time(d, b, flight, (j, 0.), clock)?.0;
                    x.v -= n * (impulse * x.mass.inv_mass);
                    x.spin -= impulse * x.mass.inv_inertia * f.arm[0].x;
                    y.v += n * (impulse * y.mass.inv_mass);
                    y.spin += impulse * y.mass.inv_inertia * f.arm[1].x;
                    let t = tangent_2d(n);
                    let point = |b: &Body, r: V| b.v + V::new(-b.spin * r.y, b.spin * r.x);
                    let slip = (point(&y, raw[1]) - point(&x, raw[0])).dot(t);
                    let arm = raw.map(|r| cross(r, t));
                    let kt = (x.mass.inv_mass + y.mass.inv_mass)
                        + arm[0] * arm[0] * x.mass.inv_inertia
                        + arm[1] * arm[1] * y.mass.inv_inertia;
                    let friction = proxies.map(|p| p.material.friction);
                    let bound = combine_friction(friction[0], friction[1]) * impulse;
                    let jt = if kt > 0. && slow {
                        // Bounded by `max` and `min`: `f32::clamp` links float
                        // formatting for its panic message.
                        check_finite((-slip / kt).max(-bound).min(bound))?
                    } else {
                        0.
                    };
                    for (end, i) in ids.into_iter().enumerate() {
                        if flight[i].clamped {
                            continue;
                        }
                        let body = &mut b[i];
                        let sign = if end == 0 { -1. } else { 1. };
                        let (j, jt) = (sign * impulse, sign * jt);
                        body.v += (n * j + t * jt) * body.mass.inv_mass;
                        body.spin += (j * f.arm[end].x + jt * arm[end]) * body.mass.inv_inertia;
                        if body.dynamic() {
                            Self::stage_path(&mut self.changed_paths, d, body, remaining)?;
                        }
                    }
                    let key = ground.logical(key);
                    let impact = Impact {
                        substep: sub,
                        toi_bits: (clock / h).to_bits(),
                        low: key.low,
                        high: key.high,
                        low_subshape: key.low_subshape,
                        high_subshape: key.high_subshape,
                        normal: [n.x, n.y, 0.],
                        impulse,
                    };
                    #[cfg(test)]
                    self.responses.push(impact);
                    if !struck {
                        continue;
                    }
                    self.impacts.push(impact);
                }
            }
        }
        for (body, state) in b.iter_mut().zip(flight.iter()) {
            if !state.clamped && h > state.at {
                body.drift(h - state.at)?;
            } else if state.clamped && state.carrier.is_none() && !state.projected {
                body.v = V::ZERO;
            }
        }
        for (x, state) in flight.iter().enumerate() {
            if let Some((y, anchor)) = state.carrier {
                let mut carrier = b[y];
                if sub + 1 == c.substeps {
                    carrier.pose = carrier.target.unwrap_or(carrier.pose);
                }
                carry(&mut b[x], &carrier, anchor, h)?;
            }
        }
        Ok(())
    }
}

/// The time the sweep certifies for two bodies from the start of a substep
/// of length `remain`, and whether it ends at an impact: none where the whole
/// substep is clear.
#[cfg(test)]
pub(crate) fn certify(
    d: &Derived,
    bodies: [Body; 2],
    (a, b): (Entity, Entity),
    remain: f32,
    seed: bool,
) -> Result<Option<(f32, bool)>, StepError> {
    certify_on(d, bodies, (a, b), remain, seed, Support::Open)
}

#[cfg(test)]
pub(crate) fn certify_on(
    d: &Derived,
    bodies: [Body; 2],
    (a, b): (Entity, Entity),
    remain: f32,
    seed: bool,
    support: Support,
) -> Result<Option<(f32, bool)>, StepError> {
    let (low, high) = (EntityKey::from_entity(a), EntityKey::from_entity(b));
    let (key, ids) = match low < high {
        true => (Pair { low, high }, [0, 1]),
        false => (
            Pair {
                low: high,
                high: low,
            },
            [1, 0],
        ),
    };
    let sweep: Sweep = (boundary::key(key, 0, 0), ids, 0., V::ZERO, support);
    let flight = [Flight::default(); 2];
    let mut work = SweepWork {
        zero_reach_seed: seed,
        ..Default::default()
    };
    let found = search(
        (&bodies, &flight),
        &sweep,
        (d, &()),
        (0., remain, PhysicsConfig::default(), false),
        Limits::default().max_ccd_advances,
        &mut work,
        Default::default(),
        (&mut 0, false, &mut [0; 5]),
    )?;
    Ok(found.map(|f| (f.0, matches!(f.1, Event::Impact(_)))))
}

#[test]
fn clamp_law_loaded_mobile_partners_keep_their_common_motion_after_relaxation() {
    let mut bodies = [Body::default(); 2];
    for b in &mut bodies {
        b.rigid.motion_kind = MotionKind::DYNAMIC;
    }
    bodies[0].mass.inv_mass = 1.;
    bodies[1].mass.inv_mass = 1. / 3.;
    bodies[0].v = V::new(4., 5.);
    bodies[1].v = V::new(-2., 1.);
    let support = Row {
        ids: [0, 1],
        n: V::Y,
        j: V::X,
        count: 1,
        swept: true,
        touching: true,
        ..Row::default()
    };
    let mut drift = Drift::default();
    drift
        .sweeps
        .push((support.key, support.ids, 0., V::Y, Support::Manifold));
    drift.flight.resize(2, Flight::default());
    drift.flight[1].clamped = true;
    drift.flight[1].projected = true;
    drift.relax_held_supports(&mut bodies, &[support], |k| k, |_| support.bears_load());
    assert_eq!(bodies.map(|b| b.v), [V::new(4., 2.), V::new(-2., 2.)]);
}
