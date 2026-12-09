use super::*;

/// A positive whole-part gap certifies a flight. Charge rounding over
/// the proposed interval, including the elapsed time on this drift arc.
// The negated comparison sends a NaN room to the refusal.
#[allow(clippy::neg_cmp_op_on_partial_ord)]
fn plane_time(gap: f32, closing: f32, elapsed: f32, left: f32, error: impl Fn(f32) -> f32) -> f32 {
    let speed = closing.max(0.);
    let fixed = error(elapsed);
    let room = gap - fixed;
    if !(room > 0.) || left <= 0. {
        return 0.;
    }
    let entire = error(elapsed + left);
    if gap > entire + speed * left {
        return f32::INFINITY;
    }
    let rate = ((entire - fixed) / left).max(0.);
    let proposed = (room / (speed + rate)).min(left);
    for t in [proposed, proposed * 0.5] {
        if gap >= error(elapsed + t) + speed * t {
            return t;
        }
    }
    0.
}

pub(super) fn approach_side(
    parts: [&geometry::Part<'_>; 2],
    proxies: [&Proxy; 2],
    key: ManifoldKey,
) -> Option<V> {
    match parts.map(|part| part.is_mesh()) {
        [true, false] => Some(
            proxies[1]
                .placed
                .part(key.high_subshape as usize)
                .interior(),
        ),
        [false, true] => Some(proxies[0].placed.part(key.low_subshape as usize).interior()),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn search(
    (b, flight): (&[Body], &[Flight]),
    &(key, ids, restitution, approach, support): &Sweep,
    (d, ground): (&Derived, &impl ground::Ground),
    (clock, remain, limit, config, last): (f32, f32, f32, PhysicsConfig, bool),
    budget: u32,
    scratch: &mut GeoScratch,
    #[cfg(test)] fault: crate::support_tests::SupportFault,
    #[cfg(test)] (work, repeat_distance, counts): (&mut u64, bool, &mut [u64; 5]),
) -> Result<Option<(f32, Event, u32)>, StepError> {
    #[cfg(test)]
    {
        counts[1] += 1;
    }
    let prescribed = ids
        .into_iter()
        .all(|i| !b[i].dynamic() || flight[i].clamped);
    let slop = config.slop;
    let ([low, high], local) = ground.shapes(d, key);
    for (i, part) in ids.into_iter().zip([low, high]) {
        b[i].check_sweep_domain(
            config.dt / config.substeps as f32,
            part.parts.solid_radius(),
        )?;
    }
    if limit == 0. {
        return Ok(None);
    }
    #[cfg(test)]
    {
        *work += 1;
    }
    let [a, z] = [(low, local.low_subshape), (high, local.high_subshape)].map(|(p, part)| {
        if prescribed && p.parts.part(part as usize).is_mesh() {
            0.
        } else {
            p.parts.sweep_slop(slop)
        }
    });
    let allowance = if prescribed { a.max(z) } else { a.min(z) };
    #[cfg(test)]
    let allowance = fault.depth(low.body.dynamic() && high.body.dynamic(), allowance, slop);
    #[cfg(test)]
    let slop = fault.depth(low.body.dynamic() && high.body.dynamic(), slop, slop);
    #[cfg(test)]
    if fault == crate::support_tests::SupportFault::ClampSupport && support == Support::Manifold {
        return Ok(Some((0., Event::Clamp(V::ZERO), 0)));
    }
    // The pair's resting depth, the least of the slop and each solid's
    // inscribed radius, before a response or a turn narrows it (D4).
    let inscribed = allowance;
    let thin = allowance > 0. && allowance < slop;
    let face_depth = if thin { allowance } else { 0. };
    let speed_tolerance = face_depth / (config.dt / config.substeps as f32);
    let supported = support != Support::Open;
    // A thin solid remains on its surface between the impact and the next
    // manifold gather. Otherwise gravity consumes its thickness in free drift.
    let allowance = if !prescribed && thin && support.responded() {
        allowance.min(f32::EPSILON)
    } else {
        allowance
    };
    let snap = paths::target_snap(
        b,
        flight,
        ids,
        [low.body.radius, high.body.radius],
        clock + remain,
        last,
    )?;
    let mut time = 0.;
    let mut tiny = false;
    let mut follows_touch = false;
    let reaches = [low.body.radius, high.body.radius];
    let eps = 1e-6 * (reaches[0] + reaches[1]).max(1.);
    // How far rotation can move each collider's support: its core's reach. A
    // core that does not turn still turns in the other body's frame.
    let turns = [low.core_reach, high.core_reach];
    for advances in 0..=budget {
        if time >= limit {
            return Ok(None);
        }
        #[cfg(test)]
        {
            counts[2] += 1;
        }
        let (a, va, ra) = at_time(d, b, flight, (ids[0], turns[0]), clock + time)?;
        let (z, vz, rz) = at_time(d, b, flight, (ids[1], turns[1]), clock + time)?;
        let (placed_a, placed_z) = (low.parts.placed(&a), high.parts.placed(&z));
        let pa = placed_a.part(local.low_subshape as usize);
        let pz = placed_z.part(local.high_subshape as usize);
        scratch.side = approach_side([&pa, &pz], [low, high], local);
        // Against a mesh the length tolerance is the scale of the coordinates
        // a gap is taken from: the other body's reach and its distance from
        // the mesh's origin, not the whole mesh's extent.
        let apart = (z.p - a.p).length();
        let eps = match (pa.is_mesh(), pz.is_mesh()) {
            (true, false) => 1e-6 * (apart + 2. * reaches[1]).max(1.),
            (false, true) => 1e-6 * (apart + 2. * reaches[0]).max(1.),
            _ => eps,
        }
        .min(slop * 0.001);
        let mut distance = || ground.narrow(key, &pa, &pz, (approach, slop), scratch);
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
        let mut p = distance();
        let plane = |n: V| {
            wide::lower(
                low.support_plane(local.low_subshape as usize, &a, a.pose.translation, -n)
                    + high.support_plane(local.high_subshape as usize, &z, a.pose.translation, n),
            )
        };
        #[cfg(test)]
        let cap = !scratch.clipped_gap_seed;
        #[cfg(not(test))]
        let cap = true;
        #[cfg(test)]
        let whole_axes = cap && !scratch.cap_tolerance_seed;
        #[cfg(not(test))]
        let whole_axes = true;
        if whole_axes && !pa.is_mesh() && !pz.is_mesh() && p.n != V::ZERO {
            if let Some((clipped, _)) = p.nearest() {
                let initial = plane(p.n);
                let n = if initial < -slop + eps
                    || initial < clipped - eps
                    || initial <= eps && (support == Support::Open || advances == budget)
                {
                    pa.separating_axis(&pz, p.n)
                } else {
                    p.n
                };
                let gap = plane(n);
                if gap > eps && (n != p.n || clipped <= eps) {
                    p.n = n;
                    p.count = 0;
                    p.lower_bound = Some(gap);
                } else if turns.contains(&0.) && gap > initial + eps && n.dot(p.n) > 0.99 {
                    // At a rounded face the clipped normal can point slightly
                    // across a long facet. Keep its contact points on the
                    // better whole-part plane through that same face.
                    p.n = n;
                    p.lower_bound = Some(gap);
                }
            }
        }
        let nearest = p.nearest();
        // The trajectory rate bounds the swept arc. The velocity derived
        // from momentum at the sample supplies the mechanical response.
        let rates = [(ids[0], a), (ids[1], z)].map(|(i, body)| {
            if let Some((y, _)) = flight[i].carrier {
                b[y].spin
            } else if flight[i].clamped {
                body.spin
            } else {
                flight[i].turn.rate
            }
        });
        // An undefined midpoint rate cannot certify a separating plane.
        if rates.into_iter().any(|r| check_vec3(r).is_err()) {
            return Err(StepError::Invalid("quaternion"));
        }
        let turning = rates[0].length() * ra + rates[1].length() * rz;
        let prescribed_roots = !a.dynamic() && !z.dynamic();
        // Angular travel beyond the resting band requires a geometric
        // certificate until a contact row or an impact supplies support.
        // Mesh regions bound travel against each front face, including
        // the next facet of a supported body crossing a crease.
        let face = pa.is_mesh() || pz.is_mesh();
        let allowance = if !face
            && !prescribed_roots
            && !supported
            && turning * (config.dt / config.substeps as f32) > allowance
        {
            0.
        } else {
            allowance
        };
        // The arc rate times reach bounds each core point's rotational speed (LLP 1188 D4).
        // Using only the rate across n requires a support plane over both shapes.
        #[cfg(test)]
        let reduced = scratch.reduced_spin_candidate;
        let across = |spin: V, _n: V, _region: bool| {
            #[cfg(test)]
            if reduced && !_region {
                return spin.cross(_n).length();
            }
            spin.length()
        };
        let closing = |n: V, region: bool| {
            (-(vz - va).dot(n) + across(rates[0], n, region) * ra)
                + across(rates[1], n, region) * rz
        };
        let left = remain - time;
        // The bound on the pair's separation: one plane for convex parts; for a
        // mesh cluster the least time over each region the other shape can reach.
        // `None` is clear for the remainder, `Some(None)` uncertified.
        // The time an axis grants: `INFINITY` for the remainder, a distance
        // advance, or `None`. A pair apart along `n` by more than `eps` is
        // clear while it cannot close that gap. A pair touching to within the
        // slop (the depth a resting contact holds), convex or a mesh region,
        // is clear while it cannot pass that floor: a body sliding on another
        // keeps its motion, and no body ends a remainder deeper than a
        // resting contact. A mesh region that can pass it advances to it; a
        // convex pair that can is met at contact.
        let mut contacts = paths::ClosingFace::new();
        for pt in &p.points[..p.count] {
            let gap = (pt.b - pt.a).dot(p.n);
            if gap <= eps + face_depth {
                let arms = [pa.arm(pt.a, a.p, p.n), pz.arm(pt.b, z.p, -p.n)];
                let speed = relative(&a, &z, arms).dot(p.n);
                contacts.add(speed, arms, gap <= eps, thin);
            }
        }
        let witness = contacts.witness(speed_tolerance);
        // The penetration allowance is for resting motion. A closing
        // point on a moving pair is an impact at the geometric surface.
        let moving =
            (vz - va).length() + a.spin.length() * reaches[0] + z.spin.length() * reaches[1]
                > config.linear_sleep_speed;
        let owes_impact =
            |vn: f32| !prescribed && paths::owes_impact(vn, moving, restitution, config);
        let contact = witness.is_some_and(|(vn, _)| owes_impact(vn));
        let mut axis = p.n;
        let mut bound: Option<Option<f32>> = (contact && advances < budget).then_some(None);
        // `share` is the part of the resting depth an axis may hold: all of it
        // for a convex pair, whose depth along any axis bounds how far a point
        // of one is inside the other; for a mesh region, the axis's cosine to
        // the triangle's front normal, as an overlap `s` along an axis bounds
        // how far the other shape reaches behind the triangle inside its
        // footprint by `s` over that cosine. An axis across the face holds
        // nothing: a solid overlapping a triangle's side within the slop can
        // still pass through it.
        let error = |n| {
            snap(n)
                + paths::drift_error(&a, va, rates[0].length(), ra, n, config.dt)
                + paths::drift_error(&z, vz, rates[1].length(), rz, n, config.dt)
        };
        if !face
            && prescribed_roots
            && turning > 0.
            && (va - vz).dot(p.n) > 2. * turning
            && paths::prescribed_end(
                [
                    (low, local.low_subshape as usize),
                    (high, local.high_subshape as usize),
                ],
                p.n,
                (allowance, error(p.n)),
                (clock + time, clock + remain, last),
                |t| paths::pair_at(d, b, flight, ids, turns, t),
                #[cfg(test)]
                work,
            )?
        {
            return Ok(None);
        }
        if !face && turning == 0. {
            if let Some(n) = ids
                .iter()
                .map(|&i| flight[i])
                .find(|f| f.anchor == Some(key) && f.projected)
                .map(|f| f.normal)
            {
                if plane(n) + allowance - error(n) >= (va - vz).dot(n).max(0.) * left {
                    return Ok(None);
                }
            }
        }
        // A dynamic pair a fast flight meets slides along the plane. Below
        // the speed D4 states, the flight ends short of its depth by twice
        // what the slide's placements round along `n`, so the slide keeps
        // room to travel.
        let reserve = |n: V, rest: f32| {
            let slide =
                |r: &Body, v: V| paths::drift_error(r, v - n * v.dot(n), 0., 0., n, config.dt);
            let rounds = slide(&a, va) + slide(&z, vz);
            if prescribed || rounds > rest {
                0.
            } else {
                (2. * rounds).min(rest)
            }
        };
        let on_axis = |n: V, sigma: f32, eps: f32, share: f32, region: bool, beta: f32| {
            let depth = if prescribed { allowance } else { slop };
            // A convex contact normal bounds separation even in overlap.
            // Mesh candidate axes also include planes behind the triangle.
            if !region && beta <= 0. && turning == 0. && sigma >= -depth + error(n) {
                return Some(f32::INFINITY);
            }
            let exact = if region { sigma } else { plane(n) };
            // A straight flight ends no deeper than the pair's resting depth.
            let resting = if prescribed { depth } else { inscribed };
            let rest = resting * share;
            let valid = exact + rest
                - reserve(n, rest)
                - turning * left
                - if turning == 0. {
                    0.
                } else {
                    32. * f32::EPSILON * (ra + rz)
                };
            if (turning == 0. || [a, z].iter().all(|r| r.centre_offset() == V::ZERO))
                && !contact
                && (prescribed || error(n) > slop * 0.25)
                && valid >= 0.
            {
                let roots =
                    paths::straight_roots(b, flight, ids, [va, vz], [a.origin(), z.origin()]);
                let dt = roots.map_or(0., |roots| {
                    paths::straight_advance(
                        roots,
                        n,
                        (valid, snap(n)),
                        (clock, time, clock + remain),
                    )
                });
                if dt > 0. {
                    return Some(dt);
                }
            }
            let rest = allowance * share;
            if prescribed && sigma + rest - error(n) >= beta.max(0.) * left {
                return Some(f32::INFINITY);
            }
            // A nonturning pair of prescribed roots at its floor that moves
            // apart along each coordinate of the plane goes no deeper: a
            // rounded translation stays between its endpoints (D4).
            let apart = |v: V, s: f32| array(v).iter().zip(array(n)).all(|(x, m)| x * m * s >= 0.);
            if !region
                && prescribed_roots
                && turning == 0.
                && apart(vz, 1.)
                && apart(va, -1.)
                && ids.into_iter().all(|i| flight[i].carrier.is_none())
                && sigma + rest + eps >= 0.
            {
                return Some(f32::INFINITY);
            }
            let floor = if sigma <= eps {
                // A pair overlapping deeper than the slop has no plane.
                if sigma < -rest - eps {
                    return None;
                }
                -rest
            } else {
                0.
            };
            let room = sigma + depth * share - error(n);
            if room >= beta.max(0.) * left
                && (beta <= 0.
                    || sigma - floor > beta * left + eps
                    || floor < 0. && allowance < slop && sigma - floor + eps >= beta * left)
            {
                Some(f32::INFINITY)
            } else if floor < 0. && region {
                (beta > 0.).then(|| (sigma - floor - eps).min(room).max(0.) / beta)
            } else {
                (sigma.min(room) > 0. && beta > 1e-6).then(|| sigma.min(room) / beta)
            }
        };
        let grant = |n: V, sigma: f32, eps: f32, share: f32, region: bool| {
            let beta = closing(n, region);
            let dt = on_axis(n, sigma, eps, share, region, beta);
            let start = flight[ids[0]].at.max(flight[ids[1]].at);
            if region
                && budget == 0
                && ids.into_iter().all(|i| flight[i].carrier.is_none())
                && !dt.is_some_and(|t| paths::can_recheck(start, clock, clock + time + t))
            {
                // The support used by a region spans its entire triangle and the
                // other part. Only the angular rate across this fixed axis can
                // move those projections.
                let speed = (va - vz).dot(n)
                    + rates[0].cross(n).length() * ra
                    + rates[1].cross(n).length() * rz;
                return on_axis(n, sigma, eps, share, region, speed);
            }
            dt
        };
        #[cfg(test)]
        let mut visits = 0;
        let mut region_hit: Option<(f32, V, [V; 2])> = None;
        let mut region_face = paths::ClosingFace::new();
        let mut face_normal = None;
        let mut coplanar = true;
        let mut certify =
            |n: V, sigma: f32, eps: f32, share: f32, region: bool, witness: Option<Witness>| {
                #[cfg(test)]
                {
                    visits += 1;
                }
                if let Some(p) = witness {
                    let arms = [pa.arm(p.a, a.p, n), pz.arm(p.b, z.p, -n)];
                    let vn = relative(&a, &z, arms).dot(n);
                    if thin {
                        coplanar &= *face_normal.get_or_insert(n) == n;
                        region_face.add(vn, arms, sigma <= eps, true);
                    }
                    if vn < -1e-6 && region_hit.is_none_or(|old| vn < old.0) {
                        region_hit = Some((vn, n, arms));
                        if owes_impact(vn) && advances < budget {
                            bound = Some(None);
                        }
                    }
                }
                let dt = match grant(n, sigma, eps, share, region) {
                    Some(t) if t == f32::INFINITY => return,
                    Some(t) => (t > 0.).then_some(t),
                    None => None,
                };
                if bound.is_none() || bound.is_some_and(|old| dt < old) || axis == V::ZERO {
                    axis = n;
                }
                bound = Some(match (bound, dt) {
                    (Some(None), _) | (_, None) => None,
                    (Some(Some(t)), Some(dt)) => Some(t.min(dt)),
                    (None, Some(dt)) => Some(dt),
                });
            };
        let travel = ((vz - va).length() + turning) * left;
        // A region's axes rank by the time each grants; one granting none
        // ranks below every other.
        let rank = |n: V, tri: [V; 3], eps: f32, share: f32| {
            let (mesh, root, other, body, part, dir) = if pa.is_mesh() {
                (low, &a, high, &z, local.high_subshape, n)
            } else {
                (high, &z, low, &a, local.low_subshape, -n)
            };
            let axis = mesh.local_plane(root, a.pose.translation, dir);
            let high = tri
                .into_iter()
                .map(|v| axis.direction.dot(v.into()))
                .fold(f64::NEG_INFINITY, f64::max);
            let sigma = wide::lower(
                other.support_plane(part as usize, body, a.pose.translation, dir)
                    - (axis.offset + high),
            );
            (
                sigma,
                grant(n, sigma, eps, share, true).unwrap_or(f32::NEG_INFINITY),
            )
        };
        let mesh = geometry::sweep_regions(
            &pa,
            &pz,
            (travel, approach, slop),
            nearest
                .is_none_or(|p| p.0 > eps)
                .then_some((eps, face_depth)),
            scratch,
            rank,
            |n, sigma, eps, share, w| certify(n, sigma, eps, share, true, w),
        );
        if !mesh {
            let mut sigma = p.lower_bound.or_else(|| nearest.map(|p| p.0));
            if cap {
                let plane = f64::from(plane(p.n));
                #[cfg(test)]
                let plane = if scratch.cap_tolerance_seed {
                    plane + f64::from(1e-6 * (reaches[0] + reaches[1]).max(1.))
                } else {
                    plane
                };
                sigma = sigma.map(|gap| gap.min(wide::lower(plane)));
            }
            match sigma {
                Some(sigma) => certify(p.n, sigma, eps, 1., false, None),
                None => return Ok(None),
            }
        }
        #[cfg(test)]
        {
            scratch.region_visits += visits;
            *work += visits;
        }
        // The relaxed floor may absorb a resting point, but a closing
        // point of a moving pair calls for a velocity change at contact.
        if bound.is_none() {
            return Ok(None);
        }
        // A clipped contact plane can be nearly parallel to a fast flight.
        // Any separating world axis certifies the same finite convex parts.
        if !face
            && bound
                .is_some_and(|dt| dt.is_none_or(|t| advances == budget || tiny || time + t == time))
        {
            // Each core point stays within one diameter of its starting
            // projection, however many turns the full arc spans.
            let swing = if ids.into_iter().all(|i| flight[i].carrier.is_none()) {
                let angles = rates.map(|r| f64::from(r.length()) * f64::from(left));
                angles
                    .into_iter()
                    .any(|angle| angle > 2.)
                    .then(|| angles[0].min(2.) * f64::from(ra) + angles[1].min(2.) * f64::from(rz))
            } else {
                None
            };
            let cells = if !face
                && !contact
                && !prescribed
                && error(p.n) > slop * 0.25
                && ids
                    .into_iter()
                    .all(|i| flight[i].carrier.is_none() && b[i].centre_offset() == V::ZERO)
            {
                paths::turning_cells(
                    [
                        (low, local.low_subshape as usize),
                        (high, local.high_subshape as usize),
                    ],
                    [a, z],
                    p.n,
                    (clock, time, clock + remain),
                    turning,
                    ra + rz,
                    inscribed - reserve(p.n, inscribed),
                    &snap,
                    |t| paths::pair_at(d, b, flight, ids, turns, t),
                )?
            } else {
                0.
            };
            let mut best = cells;
            if best == f32::INFINITY {
                return Ok(None);
            }
            for n in [p.n, V::X, -V::X, V::Y, -V::Y, V::Z, -V::Z] {
                let gap = plane(n);
                if gap > slop {
                    if let Some(swing) = swing {
                        let relative = wide::Point::from(va) - wide::Point::from(vz);
                        let closing = relative.dot(n.into()).max(0.) * f64::from(left);
                        if f64::from(gap) > swing + closing + f64::from(error(n)) {
                            return Ok(None);
                        }
                    }
                    let dt = plane_time(gap, closing(n, false), clock + time, left, |h| {
                        snap(n)
                            + paths::drift_error(&a, va, rates[0].length(), ra, n, h)
                            + paths::drift_error(&z, vz, rates[1].length(), rz, n, h)
                    });
                    if dt == f32::INFINITY {
                        return Ok(None);
                    }
                    best = best.max(dt);
                }
            }
            // An exhausted arc can reclassify along a separating plane
            // only if six such advances would double the elapsed time.
            let elapsed = clock - flight[ids[0]].at.max(flight[ids[1]].at);
            if best > 0. && time + best > time && (advances < budget || best >= elapsed * 0.125) {
                if advances == budget {
                    return Ok(Some((time + best, Event::Clamp(axis), advances)));
                }
                time += best;
                tiny = false;
                continue;
            }
        }

        if thin && coplanar {
            if let Some((n, (vn, arms))) = face_normal.zip(region_face.witness(speed_tolerance)) {
                if vn < -1e-6 {
                    region_hit = Some((vn, n, arms));
                }
            }
        }
        if let Some((vn, n, arms)) =
            region_hit.filter(|_| !prescribed && bound.is_some() && advances < budget)
        {
            let k = effective(&a, &z, arms, n, n);
            let hit = (k > 0. && k.is_finite()).then_some(Hit(n, arms, vn, k));
            return Ok(Some((
                time,
                hit.map_or(Event::Clamp(n), Event::Impact),
                advances + 1,
            )));
        }
        if let Some((vn, contact)) = witness {
            if !prescribed && bound.is_some() && vn < -1e-6 && advances < budget {
                let k = effective(&a, &z, contact, p.n, p.n);
                let hit = (k > 0. && k.is_finite()).then_some(Hit(p.n, contact, vn, k));
                return Ok(Some((
                    time,
                    hit.map_or(Event::Clamp(p.n), Event::Impact),
                    advances + 1,
                )));
            }
            if vn >= -1e-6 && turning > 0. {
                #[cfg(test)]
                if scratch.hold_turning_seed {
                    return Ok(Some((time, Event::Clamp(axis), advances)));
                }
                follows_touch = true;
            }
        }
        let front = pa.front().or_else(|| pz.front().map(|n| -n));
        let face_plane = front.is_none_or(|n| p.n.dot(n) >= 1. - 1e-6);
        let slow_angular = turning > 0.
            && nearest.is_some_and(|v| {
                turning > (vz - va).dot(p.n).abs() || !face && supported && v.0 <= slop
            });
        // A mesh cluster's plane is its support along its own normal, so a
        // turning body follows a touched cluster as it follows a convex part.
        let alternate = if !face && turning > 0. && bound == Some(None) {
            let n = pa.separating_axis(&pz, p.n);
            (plane(n) >= -eps).then_some(n)
        } else {
            None
        };
        if face_plane
            && (!face && prescribed_roots && turning > 0.
                || alternate.is_some()
                || follows_touch
                || slow_angular
                || ids.into_iter().any(|i| flight[i].anchor == Some(key)))
            && !ids.into_iter().any(|i| flight[i].carrier.is_some())
        {
            let left = remain - time;
            if left == 0. {
                return Ok(None);
            }
            #[cfg(test)]
            let probes = std::cell::Cell::new(0);
            let end_at = |dt| {
                #[cfg(test)]
                probes.set(probes.get() + 1);
                let at = clock + (time + dt);
                paths::pair_at(d, b, flight, ids, turns, at)
            };
            // A separating witness can start on a rounded surface. Bound that
            // turn inside the surface tolerance and the remaining material depth.
            let floor = if follows_touch {
                allowance.max(eps)
            } else {
                allowance
            };
            let dt = turning_advance(
                [(a, va, ra), (z, vz, rz)],
                (alternate.unwrap_or(p.n), rates),
                (0. ..=left, eps, floor.min(slop - error(p.n))),
                [
                    (low, local.low_subshape as usize),
                    (high, local.high_subshape as usize),
                ],
                end_at,
                #[cfg(test)]
                work,
            )?;
            #[cfg(test)]
            {
                counts[4] += probes.get();
            }
            if dt >= left {
                return Ok(None);
            }
            let dt = dt.max(bound.flatten().unwrap_or(0.).min(left));
            // A failed chord grants no face normal. Use the triangle
            // region's separating axis when its own bound expires.
            if advances == budget && (!face || dt > 0.) {
                return Ok(Some((time + dt, Event::Clamp(p.n), advances)));
            }
            if dt > 0. && time + dt > time {
                time += dt;
                tiny = false;
                continue;
            }
        }
        let dt = match bound {
            None => return Ok(None),
            Some(None) => return Ok(Some((time, Event::Clamp(axis), advances))),
            Some(Some(dt)) => dt.min(left),
        };
        if advances == budget || tiny || time + dt == time {
            return Ok(Some((
                (time + dt).min(remain),
                Event::Clamp(axis),
                advances,
            )));
        }
        tiny = dt < 1e-7;
        time += dt;
    }
    unreachable!()
}
