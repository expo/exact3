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

/// A positive whole-part gap certifies a flight. Charge rounding over
/// the proposed interval, including the elapsed time on this drift arc.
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

mod trajectory;
use trajectory::{at_time, carry, turning_advance};

fn approach_side(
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
fn search(
    (b, flight): (&[Body], &[Flight]),
    &(key, ids, restitution, approach, support): &Sweep,
    d: &Derived,
    (clock, remain, config, last): (f32, f32, PhysicsConfig, bool),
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
    let low = d.body(key.low).unwrap();
    let high = d.body(key.high).unwrap();
    for (i, part) in ids.into_iter().zip([low, high]) {
        b[i].check_sweep_domain(
            config.dt / config.substeps as f32,
            part.parts.solid_radius(),
        )?;
    }
    #[cfg(test)]
    {
        *work += 1;
    }
    let [a, z] = [(low, key.low_subshape), (high, key.high_subshape)].map(|(p, part)| {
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
        #[cfg(test)]
        {
            counts[2] += 1;
        }
        let (a, va, ra) = at_time(d, b, flight, (ids[0], turns[0]), clock + time)?;
        let (z, vz, rz) = at_time(d, b, flight, (ids[1], turns[1]), clock + time)?;
        let (placed_a, placed_z) = (low.parts.placed(&a), high.parts.placed(&z));
        let pa = placed_a.part(key.low_subshape as usize);
        let pz = placed_z.part(key.high_subshape as usize);
        scratch.side = approach_side([&pa, &pz], [low, high], key);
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
        let mut p = distance();
        let plane = |n: V| {
            wide::lower(
                low.support_plane(key.low_subshape as usize, &a, a.pose.translation, -n)
                    + high.support_plane(key.high_subshape as usize, &z, a.pose.translation, n),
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
                + paths::drift_error(a, va, rates[0].length(), ra, n, config.dt)
                + paths::drift_error(z, vz, rates[1].length(), rz, n, config.dt)
        };
        if !face
            && prescribed_roots
            && turning > 0.
            && (va - vz).dot(p.n) > 2. * turning
            && paths::prescribed_end(
                [
                    (low, key.low_subshape as usize),
                    (high, key.high_subshape as usize),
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
                |r: Body, v: V| paths::drift_error(r, v - n * v.dot(n), 0., 0., n, config.dt);
            let rounds = slide(a, va) + slide(z, vz);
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
                (low, &a, high, &z, key.high_subshape, n)
            } else {
                (high, &z, low, &a, key.low_subshape, -n)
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
                        (low, key.low_subshape as usize),
                        (high, key.high_subshape as usize),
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
                            + paths::drift_error(a, va, rates[0].length(), ra, n, h)
                            + paths::drift_error(z, vz, rates[1].length(), rz, n, h)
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
                    (low, key.low_subshape as usize),
                    (high, key.high_subshape as usize),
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
        (w, d): (&World, &Derived),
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
        if d.swept_colliders != 0 {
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
            self.sweep(b, d, (sub, h), c, l)?;
        }
        self.gather_paths(w, d);
        Ok(())
    }

    /// The swept event loop, kept out of line so a step without sweeps stays small.
    #[inline(never)]
    fn sweep(
        &mut self,
        b: &mut [Body],
        d: &Derived,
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
                let found = search(
                    (b, flight),
                    sweep,
                    d,
                    (clock, remaining, c, sub + 1 == c.substeps),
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
                            d,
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
                        b[i].drift_along(clock - state.at, state.turn)?;
                        state.at = clock;
                    }
                    state.advances += count;
                }
            }
            match hit {
                Event::Clamp(n) => {
                    let proxies = [d.body(key.low).unwrap(), d.body(key.high).unwrap()];
                    let n = if ids
                        .iter()
                        .all(|&i| !b[i].moving_prescription() && flight[i].carrier.is_none())
                    {
                        let placed = [0, 1].map(|e| proxies[e].parts.placed(&b[ids[e]]));
                        placed[0]
                            .part(key.low_subshape as usize)
                            .clamp_normal(&placed[1].part(key.high_subshape as usize), n)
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
                                lo.part(key.low_subshape as usize),
                                hi.part(key.high_subshape as usize),
                            );
                            self.geometry.side = approach_side([&a, &z], proxies, key);
                            let patch = geometry::sweep_patch(
                                &a,
                                &z,
                                (sweep.3, c.slop),
                                &mut self.geometry,
                            );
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
                            if d.body(if x == i { key.low } else { key.high })
                                .unwrap()
                                .core_reach
                                != 0.
                            {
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
                                let keys =
                                    [(key.low, key.low_subshape), (key.high, key.high_subshape)];
                                let parts = [end, 1 - end]
                                    .map(|e| (d.body(keys[e].0).unwrap(), keys[e].1 as usize));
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
                        let friction = |key| d.body(key).unwrap().material.friction;
                        let bound =
                            combine_friction(friction(key.low), friction(key.high)) * impulse;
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
    let sweep: Sweep = (boundary::key(key, 0, 0), ids, 0., V::ZERO, Support::Open);
    let flight = bodies.map(|b| Flight {
        turn: tumble::Turn::new(&b, remain),
        ..Default::default()
    });
    let mut scratch = GeoScratch::default();
    let found = search(
        (&bodies, &flight),
        &sweep,
        d,
        (0., remain, PhysicsConfig::default(), false),
        Limits::default().max_ccd_advances,
        &mut scratch,
        Default::default(),
        (&mut 0, false, &mut [0; 5]),
    )?;
    Ok(found.map(|f| (f.0, matches!(f.1, Event::Impact(_)))))
}
