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
    v.spin.into()
}

fn carrier_rate(c: &Body, at: V) -> V {
    c.prescribed_linear + c.spin.cross(at - c.origin())
}

fn wide_vector(v: V) -> wide::Point {
    v.into()
}
fn narrow_vector(p: wide::Point) -> V {
    p.to_vec()
}

fn displacement(body: &Body, h: f32) -> Option<(Vec3, f32)> {
    let v = body.v * h;
    check_vec3(body.p + v).ok()?;
    Some((v, tumble::speed_bound(body) * h))
}
fn query_path(_: &World, d: &Derived, path: Aabb, hit: impl FnMut(u32)) {
    d.tree.query(path, hit);
}

#[derive(Clone, Copy)]
struct Hit(V, [V; 2], f32, f32);
#[derive(Clone, Copy)]
enum Event {
    Impact(Hit),
    Clamp(V),
}

#[derive(Clone, Copy, Default)]
struct Flight {
    at: f32,
    turn: tumble::Turn,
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

#[cfg(any(test, physics_sweep_progress))]
impl Body {
    fn unconstrained(&mut self, h: f32, _flight: Flight) -> Result<(), StepError> {
        self.drift_along(h, _flight.turn)
    }
}

mod search;
mod trajectory;
use search::{approach_side, search};
use trajectory::{at_time, carry, turning_advance};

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
    /// Seed: a step that reads the first body in the world's delivery order.
    #[cfg(test)]
    pub delivery_seed: bool,
    /// Seed an uninterrupted drift with the starting world spin.
    #[cfg(test)]
    pub constant_spin_seed: bool,
    pub(crate) geometry: GeoScratch,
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
            + self.geometry.held_bytes()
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
            w.query::<&RigidBody3D>().for_each_entity(|e, _| {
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
            {
                if self.audit.observing() {
                    let paths: Vec<_> = b
                        .iter()
                        .map(|body| Flight {
                            turn: tumble::Turn::new(body, h),
                            ..Default::default()
                        })
                        .collect();
                    self.audit.interval(d, b, &paths, 0., h);
                }
            }
            for body in b.iter_mut() {
                #[cfg(test)]
                if self.constant_spin_seed {
                    body.drift_along(h, tumble::Turn::straight(body.spin))?;
                    continue;
                }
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
        flight.extend(b.iter().map(|body| Flight {
            turn: tumble::Turn::new(body, h),
            ..Default::default()
        }));

        #[cfg(test)]
        let mut iterations = 0;
        #[cfg(test)]
        let mut shortest_recheck = f64::from(h);
        #[cfg(test)]
        let dynamic = b.iter().filter(|body| body.dynamic()).count() as u64;
        let mut cache = trajectory::SweepCache::new();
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
            for (si, sweep) in self.sweeps.iter_mut().enumerate() {
                #[cfg(test)]
                {
                    self.phase_sweep += 1;
                }
                let ids = sweep.1;
                let tag = cache.tag(si, ids, flight);
                if cache.is_clear(si, tag) {
                    continue;
                }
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
                let limit = first.as_ref().map_or(f32::INFINITY, |&(best, ..)| best);
                let found = search(
                    (b, flight),
                    sweep,
                    (d, ground),
                    (clock, remaining, limit, c, sub + 1 == c.substeps),
                    cap,
                    &mut self.geometry,
                    #[cfg(test)]
                    self.fault,
                    #[cfg(test)]
                    (
                        &mut self.phase_sweep,
                        self.repeat_distance,
                        &mut self.audit.counts,
                    ),
                );
                self.geometry.side = None;
                let Some((mut t, hit, count)) = found? else {
                    if limit == f32::INFINITY {
                        cache.mark_clear(si, tag);
                    }
                    continue;
                };
                if let Event::Clamp(n) = hit {
                    let start = flight[ids[0]].at.max(flight[ids[1]].at);
                    let next = (clock + t).min(h);
                    if count == cap
                        && next > clock
                        && next < h
                        && !paths::can_recheck(start, clock, next)
                    {
                        let least = (clock + (clock - start) * 0.125).next_up().min(h);
                        let certified = trajectory::next_plane(
                            (b, flight),
                            (d, ground),
                            sweep,
                            (clock, least, h),
                            c,
                            n,
                            &mut self.geometry,
                            #[cfg(test)]
                            &mut self.phase_sweep,
                        )?;
                        self.geometry.side = None;
                        if let Some(end) = certified {
                            if end == h {
                                cache.mark_clear(si, tag);
                                continue;
                            }
                            t = end - clock;
                        }
                    }
                }
                if !writable && t >= remaining {
                    continue;
                }
                if first.as_ref().is_none_or(|&(best, ..)| t < best) {
                    first = Some((t, hit, sweep, count));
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
                    cache.touch(i);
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
                cache.invalidate_all();
            }
            clock = (clock + dt).min(h);
            let remaining = h - clock;
            for i in ids {
                cache.touch(i);
                if b[i].dynamic() && !flight[i].clamped {
                    let state = &mut flight[i];
                    if clock > state.at {
                        b[i].drift_along(clock - state.at, state.turn)?;
                        state.at = clock;
                    }
                    state.advances += count;
                }
            }
            match hit {
                Event::Clamp(n) => {
                    let n = if ids
                        .iter()
                        .all(|&i| !b[i].moving_prescription() && flight[i].carrier.is_none())
                    {
                        let placed = [0, 1].map(|e| proxies[e].parts.placed(&b[ids[e]]));
                        placed[0]
                            .part(local.low_subshape as usize)
                            .clamp_normal(&placed[1].part(local.high_subshape as usize), n)
                    } else {
                        n
                    };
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
                        cache.touch(k);
                        let state = &mut flight[k];
                        if clock > state.at {
                            b[k].drift_along(clock - state.at, state.turn)?;
                            state.at = clock;
                        }
                        b[k].v = velocity;
                        state.turn = tumble::Turn::new(&b[k], remaining);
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
                        let rotating = [0, 1].map(|end| {
                            mobile[end]
                                && proxies[end].core_reach != 0.
                                && b[ids[end]].spin != V::ZERO
                        });
                        // A distant separating axis bounds a flight but need not be
                        // a material normal about which the body can continue spinning.
                        let uncertain = [0, 1].map(|end| {
                            let b = &b[ids[end]];
                            rotating[end]
                                && paths::angular_span(
                                    b,
                                    b.spin.length(),
                                    proxies[end].core_reach,
                                    h,
                                ) * f32::EPSILON
                                    > c.slop
                        });
                        let spin_plane = uncertain.contains(&true) && {
                            let [lo, hi] =
                                [0, 1].map(|end| proxies[end].parts.placed(&b[ids[end]]));
                            let (a, z) = (
                                lo.part(local.low_subshape as usize),
                                hi.part(local.high_subshape as usize),
                            );
                            self.geometry.side = approach_side([&a, &z], proxies, local);
                            let patch =
                                ground.narrow(key, &a, &z, (sweep.3, c.slop), &mut self.geometry);
                            self.geometry.side = None;
                            patch.n.dot(n) >= 0.99
                                && patch.nearest().is_some_and(|(gap, _)| gap <= c.slop)
                        };
                        #[cfg(test)]
                        let before = ids.map(|i| (b[i].v, b[i].spin));
                        for (end, k) in ids.into_iter().enumerate() {
                            if mobile[end] {
                                b[k].v = velocity[end];
                                if rotating[end] {
                                    b[k].spin = if !uncertain[end] || spin_plane {
                                        tumble::normal_spin(&b[k], n)
                                    } else {
                                        V::ZERO
                                    };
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
                                flight[k].turn = tumble::Turn::new(&b[k], remaining);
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
                            if proxies[end].core_reach != 0. {
                                b[x].spin = tumble::normal_spin(&b[x], n);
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
                                turn: tumble::Turn::new(&b[x], remaining),
                                ..Flight::default()
                            };
                            // A supported body can exhaust the resting band at
                            // quiet speed. The ordinary island speed tests still
                            // keep a moving body awake.
                            b[x].wake |= sweep.4.unstruck();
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
                                    .all(|p| p.core_reach == 0.);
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
                Event::Impact(Hit(n, f, vn, k)) => {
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
                    let normal = n * impulse;
                    x.v -= normal * x.mass.inv_mass;
                    x.spin -= mul_vec(x.inertia, f[0].cross(normal));
                    y.v += normal * y.mass.inv_mass;
                    y.spin += mul_vec(y.inertia, f[1].cross(normal));
                    let mut push = normal;
                    if slow {
                        let friction = proxies.map(|p| p.material.friction);
                        let bound = combine_friction(friction[0], friction[1]) * impulse;
                        if bound > 0. {
                            let (t, u) = tangent_basis_3d(n);
                            let rel = relative(&x, &y, f);
                            let (jt, ju) = solve_2x2_friction(
                                effective(&x, &y, f, t, t),
                                effective(&x, &y, f, t, u),
                                effective(&x, &y, f, u, u),
                                -rel.dot(t),
                                -rel.dot(u),
                            );
                            let [jt, ju] = disk([jt, ju], bound);
                            push += t * jt + u * ju;
                        }
                    }
                    let push = check_vec3(push)?;
                    for (end, i) in ids.into_iter().enumerate() {
                        if flight[i].clamped {
                            continue;
                        }
                        let body = &mut b[i];
                        let j = if end == 0 { -push } else { push };
                        body.v += j * body.mass.inv_mass;
                        body.spin += mul_vec(body.inertia, f[end].cross(j));
                        if body.dynamic() {
                            flight[i].turn = tumble::Turn::new(body, remaining);
                            Self::stage_path(&mut self.changed_paths, d, body, remaining)?;
                        }
                    }
                    let impact = Impact {
                        substep: sub,
                        toi_bits: (clock / h).to_bits(),
                        low: key.low,
                        high: key.high,
                        low_subshape: key.low_subshape,
                        high_subshape: key.high_subshape,
                        normal: array(n),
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
                body.drift_along(h - state.at, state.turn)?;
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
                carry(&mut b[x], &carrier, anchor, h, state.turn)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) use trajectory::certify;
