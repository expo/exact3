use super::*;

/// A support plane fixed in a body frame can follow a turning face, including
/// every point tied for support at contact. The curvature encloses the whole
/// interval, including any change of the supporting feature.
fn turning_advance(
    motion: [(Body, V, f32); 2],
    n: V,
    (left, eps, slop): (f32, f32, f32),
    shape: [(&Proxy, usize); 2],
    end_at: impl Fn(f32) -> Result<[Body; 2], StepError>,
    #[cfg(test)] probes: &mut u64,
) -> Result<f32, StepError> {
    let start = motion.map(|m| m.0);
    #[allow(unused_mut)]
    let mut gap = |poses: [Body; 2], n: V| {
        #[cfg(test)]
        {
            *probes += 1;
        }
        let [a, b] = poses;
        wide::lower(
            shape[0]
                .0
                .support_plane(shape[0].1, &a, a.pose.translation, -n)
                + shape[1]
                    .0
                    .support_plane(shape[1].1, &b, a.pose.translation, n),
        )
    };
    let gap0 = gap(start, n);
    if !gap0.is_finite() || gap0 < -slop.max(eps) {
        return Ok(0.);
    }
    let pivot = |b: Body| if b.target.is_some() { b.origin() } else { b.p };
    let distance = (pivot(start[1]) - pivot(start[0])).length();
    let speed = (motion[1].1 - motion[0].1).length();
    let spins = start.map(|b| b.spin.abs());
    // A convex pair touching to within the slop is held above that floor,
    // as the support-plane advance holds it; a pair with a chain segment is
    // held at its first gap (`slop` is zero for it).
    let resting = gap0 <= slop.max(eps) || start.iter().all(|body| !body.dynamic());
    let floor = if slop < 0. || slop > 0. && resting {
        -slop
    } else {
        gap0.min(0.)
    };
    // An interval is clear when the gap, bounded below by a parabola of the
    // curvature bound through both endpoints, stays above the floor.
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
            let normal = frame.map_or(n, |i| rotate(end[i].rot, unrotate(start[i].rot, n)));
            let a = gap0 - floor;
            let b = gap(end, normal) - floor;
            if a >= 0. && b >= 0. && error <= a + b + 2. * exact_game_math::sqrt(a * b) {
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

// A test build adds its fault and its counters to the six.
#[cfg_attr(test, allow(clippy::too_many_arguments))]
#[inline(never)]
pub(super) fn search(
    (b, flight): (&[Body], &[Flight]),
    &(key, ids, restitution, approach, support): &Sweep,
    (d, ground): (&Derived, &impl ground::Ground),
    (clock, remain, config, last): (f32, f32, PhysicsConfig, bool),
    budget: u32,
    work: &mut SweepWork,
    #[cfg(test)] fault: crate::support_tests::SupportFault,
    #[cfg(test)] (visits, repeat_distance, counts): (&mut u64, bool, &mut [u64; 5]),
) -> Result<Option<(f32, Event, u32)>, StepError> {
    #[cfg(test)]
    let whole = work.whole_chain_seed;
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
    let placed = |b: &Body, i: u32| {
        let parts = if b.id == low.body.id {
            &low.parts
        } else {
            &high.parts
        };
        #[cfg(test)]
        if whole {
            return parts.placed_whole(b, i as usize);
        }
        parts.placed_part(b, i as usize)
    };
    work.count(1, 0, 0);
    #[cfg(test)]
    {
        *visits += 1;
    }
    let [a, z] = [low, high].map(|p| p.parts.sweep_slop(slop));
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
    let eps = (1e-6 * (low.body.radius + high.body.radius).max(1.)).min(slop * 0.001);
    // How far rotation can move each shape's support: its core's reach. A
    // core that does not turn still turns in the other body's frame.
    let turns = [0, 1].map(|end| {
        #[cfg(test)]
        if work.zero_reach_seed && b[ids[end]].spin == 0. {
            return 0.;
        }
        let p = [low, high][end];
        let part = [local.low_subshape, local.high_subshape][end];
        p.parts
            .part_turn(part as usize, vec2(p.body.mass.local_centre))
    });
    for advances in 0..=budget {
        #[cfg(test)]
        {
            counts[2] += 1;
        }
        let (a, va, ra) = at_time(d, b, flight, (ids[0], turns[0]), clock + time)?;
        let (z, vz, rz) = at_time(d, b, flight, (ids[1], turns[1]), clock + time)?;
        let (ga, ia, na) = placed(&a, local.low_subshape);
        let (gz, iz, nz) = placed(&z, local.high_subshape);
        work.count(0, 1, (na + nz) as u64);
        let distance = || ground.narrow::<true>(key, &ga.part(ia), &gz.part(iz), approach);
        #[cfg(test)]
        {
            *visits += 1;
            if repeat_distance {
                for _ in 0..512 {
                    std::hint::black_box(distance());
                    *visits += 1;
                }
            }
        }
        let mut p = distance();
        let exact = |n: V| {
            wide::lower(
                low.support_plane(local.low_subshape as usize, &a, a.pose.translation, -n)
                    + high.support_plane(local.high_subshape as usize, &z, a.pose.translation, n),
            )
        };
        #[cfg(test)]
        let cap = !work.clipped_gap_seed;
        #[cfg(not(test))]
        let cap = true;
        if cap
            && !ga.part(ia).is_segment()
            && !gz.part(iz).is_segment()
            && p.nearest().is_some_and(|w| w.0 > exact(p.n) + eps)
        {
            let n = ga.part(ia).separating_axis(&gz.part(iz), p.n);
            if n != p.n && exact(n) > exact(p.n).max(0.) {
                p.n = n;
                p.count = 0;
                p.lower_bound = Some(exact(n));
            }
        }
        // A far rounded witness can tilt the clipped face away from a real
        // coordinate gap. A coordinate plane bounds every authored point.
        if cap
            && !ga.part(ia).is_segment()
            && !gz.part(iz).is_segment()
            && a.p.length_squared().max(z.p.length_squared()) * (f32::EPSILON * f32::EPSILON)
                > slop * slop
        {
            let n = narrow_vector(wide::Anchor::principal(wide_vector(p.n)));
            // A rounded corner can turn the witness while the original face
            // still certifies a prescribed slide throughout the substep.
            if !a.dynamic()
                && !z.dynamic()
                && a.spin * ra == 0.
                && z.spin * rz == 0.
                && va.dot(n) == 0.
                && vz.dot(n) == 0.
                && exact(n) + allowance >= snap(n)
            {
                return Ok(None);
            }
            if n != p.n && exact(n) > exact(p.n).max(0.) + eps {
                p.n = n;
                p.count = 0;
                p.lower_bound = Some(exact(n));
            }
        }
        let nearest = p.nearest();
        let Some(mut sigma) = p.lower_bound.or_else(|| nearest.map(|p| p.0)) else {
            return Ok(None);
        };
        if cap {
            sigma = sigma.min(exact(p.n));
        }
        let rotation = |j: usize, s: f32| {
            flight[ids[j]]
                .carrier
                .map_or(s.abs(), |(y, _)| b[y].spin.abs())
        };
        let turning = rotation(0, a.spin) * ra + rotation(1, z.spin) * rz;
        let prescribed_roots = !a.dynamic() && !z.dynamic();
        // Angular travel beyond the resting band requires a geometric
        // certificate until a contact row or an impact supplies support.
        let allowance = if !prescribed_roots
            && !supported
            && turning * (config.dt / config.substeps as f32) > allowance
        {
            0.
        } else {
            allowance
        };
        let beta = -(vz - va).dot(p.n) + turning;
        // A convex pair touching to within the slop (the depth a resting
        // contact holds) is clear while it cannot pass that floor, and
        // otherwise is met at contact: a body sliding on another keeps its
        // motion. A chain segment's bound is one plane over the segment and
        // its ends, which does not hold a corner's depth, so a pair with a
        // chain is held at contact.
        let segment = ga.part(ia).is_segment() || gz.part(iz).is_segment();
        let mut contacts = paths::ClosingFace::new();
        for pt in &p.points[..p.count] {
            let gap = (pt.b - pt.a).dot(p.n);
            if gap <= eps + face_depth {
                // D2's arm `R * (a - c)`: where the placement's spacing
                // exceeds a thousandth of a round core's radius, the arm is
                // the core's offset and its radius, not the rounded point.
                let arm = |at: V, core: V, reach: V, p: V| {
                    if p.x.abs().max(p.y.abs()) * f32::EPSILON > 1e-3 * reach.length() {
                        (core - p) + reach
                    } else {
                        at - p
                    }
                };
                let arms = [
                    arm(pt.a, pt.core[0], pt.reach[0], a.p),
                    arm(pt.b, pt.core[1], pt.reach[1], z.p),
                ];
                let speed = ((z.v - a.v).dot(p.n) + cross(arms[1], p.n) * z.spin)
                    - cross(arms[0], p.n) * a.spin;
                contacts.add(speed, arms, gap <= eps, thin);
            }
        }
        let closing = contacts.witness(speed_tolerance).map(|(vn, raw)| {
            let axis = Axis::new(raw.map(|r| V::splat(cross(r, p.n))), &a, &z);
            (vn, (axis, raw))
        });
        let moving =
            (vz - va).length() + a.spin.abs() * low.body.radius + z.spin.abs() * high.body.radius
                > config.linear_sleep_speed;
        let owes_impact = !prescribed
            && advances < budget
            && closing.is_some_and(|(vn, _)| paths::owes_impact(vn, moving, restitution, config));
        let left = remain - time;
        let error = snap(p.n)
            + paths::drift_error(&a, va, rotation(0, a.spin), ra, p.n, config.dt)
            + paths::drift_error(&z, vz, rotation(1, z.spin), rz, p.n, config.dt);
        if !segment
            && prescribed_roots
            && turning > 0.
            && (va - vz).dot(p.n) > 2. * turning
            && paths::prescribed_end(
                [
                    (low, local.low_subshape as usize),
                    (high, local.high_subshape as usize),
                ],
                p.n,
                (allowance, error),
                (clock + time, clock + remain, last),
                |t| paths::pair_at(d, b, flight, ids, turns, t),
                #[cfg(test)]
                visits,
            )?
        {
            return Ok(None);
        }
        let depth = if prescribed { allowance } else { slop };
        let front = ga
            .part(ia)
            .front()
            .or_else(|| gz.part(iz).front().map(|n| -n));
        // Required trajectories may finish within their resting depth (D4),
        // touching a chain's front or behind it, where a one-sided chain
        // gives no support: a nonturning pair of prescribed roots is held to
        // that depth along the front and along its reverse.
        let required = prescribed_roots && turning == 0.;
        for n in front
            .into_iter()
            .chain(front.filter(|_| required).map(|n| -n))
        {
            let gap = exact(n);
            let speed = -(vz - va).dot(n) + turning;
            let err = snap(n)
                + paths::drift_error(&a, va, rotation(0, a.spin), ra, n, config.dt)
                + paths::drift_error(&z, vz, rotation(1, z.spin), rz, n, config.dt);
            // A chain has no interior and admits no penetration (D4): a
            // front clears a pair only within its resting depth.
            let floor = if required { -allowance } else { eps };
            if gap > floor && gap + allowance - err >= speed.max(0.) * left && !owes_impact {
                return Ok(None);
            }
        }
        let share = front.map_or(1., |f| f.dot(p.n).max(0.));
        let room = sigma + depth * share - error;
        if turning == 0. {
            if let Some(n) = ids
                .iter()
                .map(|&i| flight[i])
                .find(|f| f.anchor == Some(key) && f.projected)
                .map(|f| f.normal)
            {
                let gap = wide::lower(
                    low.support_plane(local.low_subshape as usize, &a, a.pose.translation, -n)
                        + high.support_plane(
                            local.high_subshape as usize,
                            &z,
                            a.pose.translation,
                            n,
                        ),
                );
                let room = gap + front.map_or(allowance, |f| depth * f.dot(n).max(0.))
                    - snap(n)
                    - paths::drift_error(&a, va, 0., 0., n, config.dt)
                    - paths::drift_error(&z, vz, 0., 0., n, config.dt);
                if room >= (va - vz).dot(n).max(0.) * left {
                    return Ok(None);
                }
            }
        }
        // A dynamic pair a fast flight meets slides along the plane. Below
        // the speed D4 states, the flight ends short of its depth by twice
        // what the slide's placements round along `n`, so the slide keeps
        // room to travel.
        let slide =
            |r: &Body, v: V| paths::drift_error(r, v - p.n * v.dot(p.n), 0., 0., p.n, config.dt);
        let rounds = slide(&a, va) + slide(&z, vz);
        let rest = allowance * share;
        let reserve = if prescribed || rounds > rest {
            0.
        } else {
            (2. * rounds).min(rest)
        };
        let straight = if (turning == 0. || [a, z].iter().all(|r| r.centre_offset() == V::ZERO))
            && !owes_impact
            && (prescribed || error > slop * 0.25)
        {
            // A straight flight ends no deeper than the pair's resting depth:
            // the least of the slop and each solid's inscribed radius, zero
            // against a chain (D4).
            let valid = exact(p.n) + rest
                - reserve
                - turning * left
                - if turning == 0. {
                    0.
                } else {
                    32. * f32::EPSILON * (ra + rz)
                };
            if valid >= 0. {
                let roots =
                    paths::straight_roots(b, flight, ids, [va, vz], [a.origin(), z.origin()]);
                roots.map_or(0., |roots| {
                    paths::straight_advance(
                        roots,
                        p.n,
                        (valid, snap(p.n)),
                        (clock, time, clock + remain),
                    )
                })
            } else {
                0.
            }
        } else {
            0.
        };

        let cells = if !segment
            && !owes_impact
            && !prescribed
            && straight != f32::INFINITY
            && error > slop * 0.25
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
                inscribed - reserve,
                &snap,
                |t| paths::pair_at(d, b, flight, ids, turns, t),
            )?
        } else {
            0.
        };
        let straight = straight.max(cells);
        if straight == f32::INFINITY
            || prescribed && sigma + allowance * share - error >= beta.max(0.) * left
        {
            return Ok(None);
        }
        if (beta <= 0. || sigma > beta * left + eps) && room >= beta.max(0.) * left {
            return Ok(None);
        }
        if !owes_impact
            && !segment
            && allowance > 0.
            && sigma <= eps
            && room >= beta.max(0.) * left
            && sigma + allowance > beta * left + if allowance < slop { -eps } else { eps }
        {
            return Ok(None);
        }
        if let Some((vn, (contact, raw))) = closing {
            if !prescribed && vn < -1e-6 && advances < budget {
                let hit = (contact.diag.x > 0. && contact.diag.x.is_finite())
                    .then_some(Hit(p.n, contact, vn, raw));
                return Ok(Some((
                    time,
                    hit.map_or(Event::Clamp(p.n), Event::Impact),
                    advances + 1,
                )));
            }
            if vn >= -1e-6 && turning > 0. {
                #[cfg(test)]
                if work.hold_turning_seed {
                    return Ok(Some((time, Event::Clamp(p.n), advances)));
                }
                follows_touch = true;
            }
        }
        // A pivot can retain a small positive gap while the angular bound
        // predicts closure. The chord also certifies this part of its turn.
        let pivot = supported && !segment && turning > 0. && nearest.is_some_and(|v| v.0 <= slop);
        if !segment
            && ids.into_iter().all(|i| flight[i].carrier.is_none())
            && (prescribed_roots && turning > 0.
                || follows_touch
                || pivot
                || ids.into_iter().any(|i| flight[i].anchor == Some(key)))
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
            let dt = turning_advance(
                [(a, va, ra), (z, vz, rz)],
                p.n,
                (left, eps, allowance.min(slop - error)),
                [
                    (low, local.low_subshape as usize),
                    (high, local.high_subshape as usize),
                ],
                end_at,
                #[cfg(test)]
                visits,
            )?;
            #[cfg(test)]
            {
                counts[4] += probes.get();
            }
            let dt = dt.max(straight.min(left));
            if dt >= left {
                return Ok(None);
            }
            if advances == budget {
                return Ok(Some((time + dt, Event::Clamp(p.n), advances)));
            }
            if dt >= 1e-7 && time + dt > time {
                time += dt;
                tiny = false;
                continue;
            }
        }
        // Required trajectories may meet and finish within the resting
        // depth (D4). A nonturning pair of prescribed roots at its floor
        // that moves apart along each coordinate of the plane goes no
        // deeper: a rounded translation stays between its endpoints.
        let apart = |v: V, s: f32| {
            array(v)
                .iter()
                .zip(array(p.n))
                .all(|(x, n)| x * n * s >= 0.)
        };
        if prescribed_roots
            && turning == 0.
            && apart(vz, 1.)
            && apart(va, -1.)
            && ids.into_iter().all(|i| flight[i].carrier.is_none())
            && sigma + allowance * share + eps >= 0.
        {
            return Ok(None);
        }
        // One touching where its search starts advances to its floor.
        let floor = prescribed_roots && turning == 0. && time == 0. && sigma <= 0. && room > 0.;
        if sigma <= 0. && !floor {
            return Ok(Some((time, Event::Clamp(p.n), advances)));
        }
        let dt = (if floor { room } else { sigma.min(room).max(0.) } / beta)
            .max(straight)
            .min(remain - time);
        if advances == budget || beta <= 1e-6 || tiny || time + dt == time {
            return Ok(Some(((time + dt).min(remain), Event::Clamp(p.n), advances)));
        }
        tiny = dt < 1e-7;
        time += dt;
    }
    unreachable!()
}
