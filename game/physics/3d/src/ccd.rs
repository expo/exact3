use super::*;

#[derive(Clone, Copy)]
struct Hit(V, [V; 2], f32, f32);
#[derive(Clone, Copy, Default)]
struct Flight {
    at: f32,
    advances: u32,
    clamped: bool,
    /// A body clamped against a prescribed blocker rides in that blocker's
    /// frame: its slot, and the body's centre and rotation relative to it.
    carrier: Option<(usize, V, Quat)>,
}

/// Places a carried body at its relative placement in the carrier's frame.
fn carry(body: &mut Body, carrier: &Body, (at, turn): (V, Quat)) -> Result<(), StepError> {
    body.p = carrier.p + carrier.rot.rotate(at);
    body.rot = canonical_quat((carrier.rot * turn).normalize())?;
    body.pose.rotation = body.rot;
    body.drift(0.)
}

/// A body at absolute substep time `t`, with the velocity and angular radius
/// that bound the speed from then on of the points of a collider whose core
/// reaches `turn` from the body's centre of mass.
fn at_time(
    b: &[Body],
    flight: &[Flight],
    (i, turn): (usize, f32),
    t: f32,
) -> Result<(Body, V, f32), StepError> {
    let mut body = b[i];
    let f = flight[i];
    if let Some((y, at, rotation)) = f.carrier {
        let mut c = b[y];
        if t > flight[y].at {
            c.drift(t - flight[y].at)?;
        }
        carry(&mut body, &c, (at, rotation))?;
        let arm = body.p - c.origin();
        body.v = c.prescribed_linear + c.spin.cross(arm);
        body.spin = c.spin;
        body.mass.inv_mass = 0.;
        body.inertia = [0.; 6];
        let r = turn + arm.length() + vec3(c.mass.local_centre).length();
        return Ok((body, c.prescribed_linear, r));
    }
    if f.clamped {
        body.v = V::ZERO;
        body.spin = V::ZERO;
        body.mass.inv_mass = 0.;
        body.inertia = [0.; 6];
    } else if t > f.at {
        body.drift(t - f.at)?;
    }
    if body.target.is_some() {
        let r = turn + vec3(body.mass.local_centre).length();
        return Ok((body, body.prescribed_linear, r));
    }
    Ok((body, body.v, turn))
}

/// A support plane fixed in a body frame can follow a turning face, including
/// every point tied for support at contact. The curvature encloses the whole
/// interval, including any change of the supporting feature.
fn turning_advance(
    motion: [(Body, V, f32); 2],
    n: V,
    (left, eps): (f32, f32),
    shape: [(&Geometry, usize); 2],
    end_at: impl Fn(f32) -> Result<[Body; 2], StepError>,
    #[cfg(test)] probes: &mut u64,
) -> Result<f32, StepError> {
    let start = motion.map(|m| m.0);
    let [(part_a, ka), (part_b, kb)] = shape;
    #[allow(unused_mut)]
    let mut gap = |poses: [Body; 2], n: V| {
        #[cfg(test)]
        {
            *probes += 1;
        }
        let [a, b] = poses;
        let ga = part_a.placed(&a);
        let gb = part_b.placed(&b);
        ga.part(ka).lowest(-n, a.p) + gb.part(kb).lowest(n, a.p)
    };
    let gap0 = gap(start, n);
    if !gap0.is_finite() || gap0 < -eps {
        return Ok(0.);
    }
    let pivot = |b: Body| if b.target.is_some() { b.origin() } else { b.p };
    let distance = (pivot(start[1]) - pivot(start[0])).length();
    let speed = (motion[1].1 - motion[0].1).length();
    let spins = start.map(|b| b.spin.length());
    let floor = gap0.min(0.);
    #[allow(unused_mut)]
    let mut clear = |dt| -> Result<bool, StepError> {
        let end = end_at(dt)?;
        for frame in [None, Some(0), Some(1)] {
            let rate = frame.map_or(0., |i| spins[i]);
            if frame.is_some() && rate == 0. {
                continue;
            }
            let cores = [0, 1].map(|i| {
                (
                    if frame == Some(i) {
                        0.
                    } else {
                        spins[i] + rate
                    },
                    motion[i].2,
                )
            });
            let error = support_chord_error(dt, distance, speed, rate, cores);
            let normal = frame.map_or(n, |i| end[i].rot.rotate(start[i].rot.inverse().rotate(n)));
            let a = gap0 - floor;
            let b = gap(end, normal) - floor;
            if b >= 0. && error <= a + b + 2. * exact_game_math::sqrt(a * b) {
                return Ok(true);
            }
        }
        Ok(false)
    };
    if clear(left)? {
        return Ok(left);
    }
    let mut no = left;
    for _ in 0..24 {
        let mut yes = no * 0.5;
        if !clear(yes)? {
            no = yes;
            continue;
        }
        for _ in 0..7 {
            let trial = (yes + no) * 0.5;
            if clear(trial)? {
                yes = trial;
            } else {
                no = trial;
            }
        }
        return Ok(yes);
    }
    Ok(0.)
}

fn search(
    (b, flight): (&[Body], &[Flight]),
    &(key, ids, _, approach): &Sweep,
    d: &Derived,
    (clock, remain, slop): (f32, f32, f32),
    budget: u32,
    scratch: &mut GeoScratch,
    #[cfg(test)] (work, repeat_distance): (&mut u64, bool),
) -> Result<Option<(f32, Option<Hit>, u32)>, StepError> {
    let low = d.body(key.low).unwrap();
    let high = d.body(key.high).unwrap();
    #[cfg(test)]
    {
        *work += 1;
    }
    let mut time = 0.;
    let mut tiny = false;
    let mut follows_touch = false;
    let reaches = [low.body.radius, high.body.radius];
    let eps = 1e-6 * (reaches[0] + reaches[1]).max(1.);
    // How far rotation can move each collider's support: its core's reach. A
    // core that does not turn still turns in the other body's frame.
    let turns = [0, 1].map(|end| {
        let p = [low, high][end];

        p.parts.turn(vec3(p.body.mass.local_centre))
    });
    for advances in 0..=budget {
        let (a, va, ra) = at_time(b, flight, (ids[0], turns[0]), clock + time)?;
        let (z, vz, rz) = at_time(b, flight, (ids[1], turns[1]), clock + time)?;
        let (placed_a, placed_z) = (low.parts.placed(&a), high.parts.placed(&z));
        let pa = placed_a.part(key.low_subshape as usize);
        let pz = placed_z.part(key.high_subshape as usize);
        // Against a mesh the length tolerance is the scale of the coordinates
        // a gap is taken from: the other body's reach and its distance from
        // the mesh's origin, not the whole mesh's extent.
        let apart = (z.p - a.p).length();
        let eps = match (pa.is_mesh(), pz.is_mesh()) {
            (true, false) => 1e-6 * (apart + 2. * reaches[1]).max(1.),
            (false, true) => 1e-6 * (apart + 2. * reaches[0]).max(1.),
            _ => eps,
        };
        let mut distance = || geometry::sweep_patch(&pa, &pz, (approach, slop), scratch);
        #[cfg(test)]
        {
            *work += 1;
            if repeat_distance {
                for _ in 0..512 {
                    std::hint::black_box(distance());
                    *work += 1;
                }
            }
        }
        let p = distance();
        let nearest = p.nearest();
        let turning = a.spin.length() * ra + z.spin.length() * rz;
        let closing = |n: V| (-(vz - va).dot(n) + a.spin.length() * ra) + z.spin.length() * rz;
        let left = remain - time;
        // The bound on the pair's separation: one plane for convex parts; for a
        // mesh cluster the least time over each region the other shape can reach.
        // `None` is clear for the remainder, `Some(None)` uncertified.
        let mut bound: Option<Option<f32>> = None;
        // The time an axis grants: `INFINITY` for the remainder, a distance
        // advance, or `None`. A pair apart along `n` by more than `eps` is
        // clear while it cannot close that gap. Against a mesh region, a pair
        // touching to within the slop (the depth a resting contact holds) is
        // clear while it cannot pass that floor: a body sliding on a cluster
        // keeps its motion, and no body ends a remainder deeper than a
        // resting contact.
        let grant = |n: V, sigma: f32, eps: f32, region: bool| {
            let beta = closing(n);
            let floor = if region && sigma <= eps {
                // A region overlapping deeper than the slop has no plane.
                if sigma < -slop {
                    return None;
                }
                -slop
            } else {
                0.
            };
            if beta <= 0. || sigma - floor > beta * left + eps {
                Some(f32::INFINITY)
            } else if floor < 0. {
                Some((sigma - floor - eps).max(0.) / beta)
            } else {
                (sigma > 0. && beta > 1e-6).then(|| sigma / beta)
            }
        };
        #[cfg(test)]
        let mut visits = 0;
        let mut region_hit: Option<(f32, V, [V; 2])> = None;
        let mut certify = |n: V, sigma: f32, eps: f32, region: bool, witness: Option<Witness>| {
            #[cfg(test)]
            {
                visits += 1;
            }
            if let Some(p) = witness {
                let arms = [p.a - a.p, p.b - z.p];
                let vn = relative(&a, &z, arms).dot(n);
                if vn < -1e-6 && region_hit.is_none_or(|old| vn < old.0) {
                    region_hit = Some((vn, n, arms));
                }
            }
            let dt = match grant(n, sigma, eps, region) {
                Some(t) if t == f32::INFINITY => return,
                Some(t) => (t > 0.).then_some(t),
                None => None,
            };
            bound = Some(match (bound, dt) {
                (Some(None), _) | (_, None) => None,
                (Some(Some(t)), Some(dt)) => Some(t.min(dt)),
                (None, Some(dt)) => Some(dt),
            });
        };
        let travel = ((vz - va).length() + turning) * left;
        // A region's axes rank by the time each grants; one granting none
        // ranks below every other.
        let rank =
            |n: V, sigma: f32, eps: f32| grant(n, sigma, eps, true).unwrap_or(f32::NEG_INFINITY);
        let mesh = geometry::sweep_regions(
            &pa,
            &pz,
            (travel, approach, slop),
            nearest.is_none_or(|p| p.0 > eps).then_some(eps),
            scratch,
            rank,
            |n, sigma, eps, w| certify(n, sigma, eps, true, w),
        );
        if !mesh {
            let mut sigma = p.lower_bound.or_else(|| nearest.map(|p| p.0));
            #[cfg(test)]
            let cap = !scratch.clipped_gap_seed;
            #[cfg(not(test))]
            let cap = true;
            if cap && (pa.is_hull() || pz.is_hull()) {
                // A clipped hull witness can miss a sharp corner nearer along
                // `n`. The planes through both supports bound the gap along `n`
                // to within binary32 rounding, which the sweep's `eps` covers as
                // it does every certified advance.
                let plane = pa.lowest(-p.n, a.p) + pz.lowest(p.n, a.p);
                sigma = sigma.map(|gap| gap.min(plane + eps));
            }
            match sigma {
                Some(sigma) => certify(p.n, sigma, eps, false, None),
                None => return Ok(None),
            }
        }
        #[cfg(test)]
        {
            scratch.region_visits += visits;
            *work += visits;
        }
        if let Some((vn, n, arms)) = region_hit.filter(|_| advances < budget) {
            let k = effective(&a, &z, arms, n, n);
            let hit = (k > 0. && k.is_finite()).then_some(Hit(n, arms, vn, k));
            return Ok(Some((time, hit, advances + 1)));
        }
        let closing = p.points[..p.count]
            .iter()
            .filter(|pt| (pt.b - pt.a).dot(p.n) <= eps)
            .map(|pt| {
                let arms = [pt.a - a.p, pt.b - z.p];
                (relative(&a, &z, arms).dot(p.n), arms)
            })
            .min_by(|a, b| norm_zero(a.0).total_cmp(&norm_zero(b.0)));
        if let Some((vn, contact)) = closing {
            if vn < -1e-6 && advances < budget {
                let k = effective(&a, &z, contact, p.n, p.n);
                let hit = (k > 0. && k.is_finite()).then_some(Hit(p.n, contact, vn, k));
                return Ok(Some((time, hit, advances + 1)));
            }
            if vn >= -1e-6 && turning > 0. {
                #[cfg(test)]
                if scratch.hold_turning_seed {
                    return Ok(Some((time, None, advances)));
                }
                follows_touch = true;
            }
        }
        let slow_angular = turning > (vz - va).dot(p.n).abs() && nearest.is_some();
        // A mesh cluster's plane is its support along its own normal, so a
        // turning body follows a touched cluster as it follows a convex part.
        if (follows_touch || slow_angular)
            && advances < budget
            && !ids.into_iter().any(|i| flight[i].carrier.is_some())
        {
            let left = remain - time;
            if left == 0. {
                return Ok(None);
            }
            let end_at = |dt| {
                let at = clock + (time + dt);
                Ok([
                    at_time(b, flight, (ids[0], turns[0]), at)?.0,
                    at_time(b, flight, (ids[1], turns[1]), at)?.0,
                ])
            };
            let dt = turning_advance(
                [(a, va, ra), (z, vz, rz)],
                p.n,
                (left, eps),
                [
                    (&low.parts, key.low_subshape as usize),
                    (&high.parts, key.high_subshape as usize),
                ],
                end_at,
                #[cfg(test)]
                work,
            )?;
            if dt >= left {
                return Ok(None);
            }
            if dt >= 1e-7 && time + dt > time {
                time += dt;
                tiny = false;
                continue;
            }
        }
        let dt = match bound {
            None => return Ok(None),
            Some(None) => return Ok(Some((time, None, advances))),
            Some(Some(dt)) => dt.min(left),
        };
        if advances == budget || tiny || time + dt == time {
            return Ok(Some((time, None, advances)));
        }
        tiny = dt < 1e-7;
        time += dt;
    }
    unreachable!()
}
#[derive(Default)]
pub(crate) struct Drift {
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
    pub(crate) geometry: GeoScratch,
    flight: Vec<Flight>,
}
impl Drift {
    #[cfg(test)]
    pub(crate) fn held_bytes(&self) -> usize {
        use crate::work_laws::bytes;
        bytes(&self.sweeps)
            + bytes(&self.impacts)
            + bytes(&self.discovered)
            + bytes(&self.flight)
            + self.geometry.held_bytes()
    }
    pub fn drift(
        &mut self,
        b: &mut [Body],
        (_w, d): (&World, &Derived),
        sub: u32,
        c: PhysicsConfig,
        l: Limits,
    ) -> Result<(), StepError> {
        let h = c.dt / c.substeps as f32;
        #[cfg(test)]
        if self.delivery_seed {
            let mut first = None;
            _w.query::<&RigidBody3D>().for_each_entity(|e, _| {
                first.get_or_insert(e.index);
            });
            if let Some(body) = b.iter_mut().find(|body| Some(body.id.index) == first) {
                body.v.x += 1e-3;
            }
        }
        // A swept body the solve sent beyond its predicted bound meets the
        // meshes along its new path, as it meets any body after an impact.
        for body in b.iter() {
            if !body.dynamic() || body.rigid.ccd_mode & !NO_SLEEP != 1 {
                continue;
            }
            for id in
                std::iter::once(body.id.index).chain(d.children(body.id.index).iter().copied())
            {
                let end = body.p + body.v * h;
                let Some(p) = d.get(id).filter(|_| check_vec3(end).is_ok()) else {
                    continue;
                };
                let path = bounds(&[body.p, end], p.body.radius);
                let inside = (0..3).all(|k| {
                    array(path.min)[k] >= array(p.bound.min)[k]
                        && array(path.max)[k] <= array(p.bound.max)[k]
                });
                if !inside {
                    d.tree.query(path, |j| {
                        let mesh = d.get(j).is_some_and(|q| q.placed.part(0).is_mesh());
                        if mesh {
                            self.discovered.extend(d.candidate(p, j, path));
                        }
                    });
                }
            }
        }
        if self.sweeps.is_empty() {
            for b in b {
                b.drift(h)?;
            }
            return Ok(());
        }
        self.sweep(b, (_w, d), (sub, h), c, l)
    }
    /// The swept event loop, kept out of line so a step without sweeps stays small.
    #[inline(never)]
    fn sweep(
        &mut self,
        b: &mut [Body],
        (_w, d): (&World, &Derived),
        (sub, h): (u32, f32),
        c: PhysicsConfig,
        l: Limits,
    ) -> Result<(), StepError> {
        let mut clock = 0.;
        let flight = &mut self.flight;
        flight.clear();
        flight.resize(b.len(), Flight::default());

        #[cfg(test)]
        let mut iterations = 0;
        // Hits that fall exactly at the substep's end are drained too, in key
        // order; a clamp there has no remainder to hold.
        while clock <= h {
            let remaining = h - clock;
            #[cfg(test)]
            {
                iterations += 1;
                let dynamic = b.iter().filter(|body| body.dynamic()).count() as u64;
                super::geometry_corpus::assert_clamp_iterations(
                    iterations,
                    dynamic,
                    l.max_ccd_advances,
                );
            }
            let mut first: Option<(f32, Option<Hit>, &Sweep, u32)> = None;
            for sweep in &self.sweeps {
                #[cfg(test)]
                {
                    self.phase_sweep += 1;
                }
                let ids = sweep.1;
                if !ids
                    .into_iter()
                    .any(|i| b[i].dynamic() && !flight[i].clamped)
                {
                    continue;
                }
                let cap = l.max_ccd_advances - flight[ids[0]].advances.max(flight[ids[1]].advances);
                if let Some((t, hit, count)) = search(
                    (b, flight),
                    sweep,
                    d,
                    (clock, remaining, c.slop),
                    cap,
                    &mut self.geometry,
                    #[cfg(test)]
                    (&mut self.phase_sweep, self.repeat_distance),
                )? {
                    if first.as_ref().is_none_or(|&(best, ..)| t < best) {
                        first = Some((t, hit, sweep, count));
                    }
                }
            }
            let Some((dt, hit, &(key, ids, restitution, _), count)) = first else {
                break;
            };
            if remaining == 0. && hit.is_none() {
                break;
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
                None => {
                    let [i, j] = ids;
                    for (x, y) in [(i, j), (j, i)] {
                        if b[x].dynamic() && !flight[x].clamped {
                            flight[x] = Flight {
                                clamped: true,
                                ..Flight::default()
                            };
                            b[x].wake = true;
                            // A body clamped against a prescribed blocker, or against a body
                            // riding one, rides that blocker for the remainder; candidates
                            // along that path are found before its end is placed.
                            let carrier = if b[y].target.is_some() {
                                Some(y)
                            } else {
                                flight[y].carrier.map(|c| c.0)
                            };
                            if let Some(y) = carrier {
                                let mut blocker = b[y];
                                blocker.drift(clock - flight[y].at)?;
                                let inverse = blocker.rot.inverse();
                                let relative =
                                    (inverse.rotate(b[x].p - blocker.p), inverse * b[x].rot);
                                flight[x].carrier = Some((y, relative.0, relative.1));
                                let mut end = b[y];
                                end.drift(h - flight[y].at)?;
                                let mut ridden = b[x];
                                carry(&mut ridden, &end, relative)?;
                                for id in std::iter::once(b[x].id.index)
                                    .chain(d.children(b[x].id.index).iter().copied())
                                {
                                    let p = d.get(id).unwrap();
                                    let path = bounds(&[b[x].p, ridden.p], p.body.radius);
                                    d.tree.query(path, |id| {
                                        self.discovered.extend(d.candidate(p, id, path))
                                    });
                                }
                            }
                        }
                    }
                    self.clamped = self
                        .clamped
                        .checked_add(1)
                        .ok_or(StepError::Overflow("clamped CCD"))?;
                }
                Some(Hit(n, f, vn, k)) => {
                    let bounce = f32::from(vn < -c.restitution_threshold) * restitution;
                    let impulse = check_finite(-(1. + bounce) * vn / k)?;
                    for (end, i) in ids.into_iter().enumerate() {
                        if flight[i].clamped {
                            continue;
                        }
                        let body = &mut b[i];
                        let j = if end == 0 { -impulse } else { impulse };
                        body.v += n * (j * body.mass.inv_mass);
                        body.spin += mul_vec(body.inertia, f[end].cross(n * j));
                        if !body.dynamic() {
                            continue;
                        }
                        for id in std::iter::once(body.id.index)
                            .chain(d.children(body.id.index).iter().copied())
                        {
                            let p = d.get(id).unwrap();
                            let path = bounds(
                                &[body.p, check_vec3(body.p + body.v * remaining)?],
                                p.body.radius,
                            );
                            d.tree
                                .query(path, |id| self.discovered.extend(d.candidate(p, id, path)));
                        }
                    }
                    self.impacts.push(Impact {
                        substep: sub,
                        toi_bits: (clock / h).to_bits(),
                        low: key.low,
                        high: key.high,
                        low_subshape: key.low_subshape,
                        high_subshape: key.high_subshape,
                        normal: array(n),
                        impulse,
                    });
                    capacity("impacts", self.impacts.len() as u64, l.max_impacts)?;
                }
            }
        }
        for (body, state) in b.iter_mut().zip(flight.iter()) {
            if !state.clamped && h > state.at {
                body.drift(h - state.at)?;
            }
        }
        for (x, state) in flight.iter().enumerate() {
            if let Some((y, at, turn)) = state.carrier {
                let carrier = b[y];
                carry(&mut b[x], &carrier, (at, turn))?;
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
    let sweep: Sweep = (boundary::key(key, 0, 0), ids, 0., V::ZERO);
    let flight = [Flight::default(); 2];
    let mut scratch = GeoScratch::default();
    let slop = PhysicsConfig::default().slop;
    let found = search(
        (&bodies, &flight),
        &sweep,
        d,
        (0., remain, slop),
        Limits::default().max_ccd_advances,
        &mut scratch,
        (&mut 0, false),
    )?;
    Ok(found.map(|f| (f.0, f.1.is_some())))
}
