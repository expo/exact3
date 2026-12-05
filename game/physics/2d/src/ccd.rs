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
fn search(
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
