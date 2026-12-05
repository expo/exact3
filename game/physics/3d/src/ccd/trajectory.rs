use super::*;

/// Place the attached root in the moving frame at the shared clock.
pub(super) fn carry(
    body: &mut Body,
    carrier: &Body,
    anchor: wide::Anchor,
    t: f32,
    turn: tumble::Turn,
) -> Result<(), StepError> {
    if anchor.round && t > anchor.at {
        body.drift_along(t - anchor.at, turn)?;
    } else if !anchor.round {
        body.pose.rotation = canonical_quat(anchor.orientation(carrier.pose.rotation))?;
        body.rot = body.pose.rotation;
        body.inertia = world_inv_inertia(body.rot, body.mass.inv_inertia);
        body.spin = carrier.spin;
    }
    body.pose.translation = check_vec3(anchor.position(carrier.pose))?;
    body.p = body.pose.translation + body.centre_offset();
    body.v = carrier_rate(carrier, body.p);
    Ok(())
}

/// A body at absolute substep time `t`, with the velocity and angular radius
/// that bound the speed from then on of the points of a collider whose core
/// reaches `turn` from the body's centre of mass.
pub(super) fn at_time(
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
        carry(&mut body, &c, anchor, t, f.turn)?;
        let arm = anchor.offset.length() as f32 + body.centre_offset().length();
        body.mass.inv_mass = 0.;
        body.inertia = [0.; 6];
        let r = turn + arm;
        return Ok((body, c.prescribed_linear, r));
    }
    if f.clamped {
        body.v = V::ZERO;
        body.spin = V::ZERO;
        body.mass.inv_mass = 0.;
        body.inertia = [0.; 6];
    } else if t > f.at {
        body.drift_along(t - f.at, f.turn)?;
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
pub(super) fn turning_advance(
    motion: [(Body, V, f32); 2],
    (n, rates): (V, [V; 2]),
    (times, eps, slop): (std::ops::RangeInclusive<f32>, f32, f32),
    shape: [(&Proxy, usize); 2],
    end_at: impl Fn(f32) -> Result<[Body; 2], StepError>,
    #[cfg(test)] probes: &mut u64,
) -> Result<f32, StepError> {
    let left = *times.end();
    let start = motion.map(|m| m.0);
    let [(part_a, ka), (part_b, kb)] = shape;
    #[allow(unused_mut)]
    let mut gap = |poses: [Body; 2], n: V| {
        #[cfg(test)]
        {
            *probes += 1;
        }
        let [a, b] = poses;
        wide::lower(
            part_a.support_plane(ka, &a, a.pose.translation, -n)
                + part_b.support_plane(kb, &b, a.pose.translation, n),
        )
    };
    let gap0 = gap(start, n);
    if !gap0.is_finite() || gap0 < -slop.max(eps) {
        return Ok(0.);
    }
    let pivot = |b: Body| if b.target.is_some() { b.origin() } else { b.p };
    let distance = (pivot(start[1]) - pivot(start[0])).length();
    let speed = (motion[1].1 - motion[0].1).length();
    let spins = rates.map(|r| r.length());
    // A pair touching to within the slop is held above that floor, as the
    // support-plane advance holds it.
    let resting = gap0 <= slop.max(eps) || start.iter().all(|body| !body.dynamic());
    let floor = if slop < 0. || slop > 0. && resting {
        -slop
    } else {
        gap0.min(0.)
    };
    #[allow(unused_mut)]
    let mut clear = |dt| -> Result<bool, StepError> {
        let end = end_at(dt)?;
        for frame in [None, Some(0), Some(1)] {
            let rate = frame.map_or(0., |i| spins[i]);
            if frame.is_some()
                && (rate == 0.
                    || part_a.parts.part(ka).is_mesh()
                    || part_b.parts.part(kb).is_mesh())
            {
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
        let mut yes = (no * 0.5).max(*times.start());
        if yes >= no {
            break;
        }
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

/// A changing closest feature can exhaust its current plane before the parts
/// meet. Prove the entire proposed interval on a plane from its far end.
// A test build adds its work counter to the seven.
#[cfg_attr(test, allow(clippy::too_many_arguments))]
pub(super) fn next_plane(
    (b, flight): (&[Body], &[Flight]),
    (d, ground): (&Derived, &impl ground::Ground),
    &(key, ids, _, approach, support): &Sweep,
    (clock, least, horizon): (f32, f32, f32),
    c: PhysicsConfig,
    normal: V,
    geo: &mut GeoScratch,
    #[cfg(test)] work: &mut u64,
) -> Result<Option<f32>, StepError> {
    if ids
        .into_iter()
        .any(|i| b[i].target.is_some() || flight[i].carrier.is_some())
    {
        return Ok(None);
    }
    let (proxies, key) = ground.shapes(d, key);
    let parts = [key.low_subshape as usize, key.high_subshape as usize];
    let reach = proxies.map(|p| p.core_reach);
    let rates = ids.map(|i| {
        if flight[i].clamped {
            V::ZERO
        } else {
            flight[i].turn.rate
        }
    });
    let turning = rates[0].length() * reach[0] + rates[1].length() * reach[1];
    if turning == 0. {
        return Ok(None);
    }
    let shape = [0, 1].map(|i| (proxies[i], parts[i]));
    let state = |t| -> Result<[Body; 2], StepError> { paths::pair_at(d, b, flight, ids, reach, t) };
    let start = state(clock)?;
    let motion = [0, 1].map(|i| (start[i], start[i].v, reach[i]));
    let mut depth = proxies[0]
        .parts
        .sweep_slop(c.slop)
        .min(proxies[1].parts.sweep_slop(c.slop));
    if depth < c.slop && support.responded() {
        depth = depth.min(f32::EPSILON);
    }
    if shape.iter().any(|(p, k)| p.parts.part(*k).is_mesh())
        || support == Support::Open && turning * c.dt / c.substeps as f32 > depth
    {
        depth = 0.;
    }
    for end in [horizon, least] {
        let Ok(last) = state(end) else { continue };
        let (a, z) = (
            proxies[0].parts.placed(&last[0]),
            proxies[1].parts.placed(&last[1]),
        );
        let (lo, hi) = (a.part(parts[0]), z.part(parts[1]));
        geo.side = approach_side([&lo, &hi], proxies, key);
        let future = geometry::sweep_patch(&lo, &hi, (approach, c.slop), geo).n;
        let dt = end - clock;
        for n in [normal, future] {
            if n == V::ZERO {
                continue;
            }
            let error = (0..2)
                .map(|i| {
                    paths::drift_error(&start[i], start[i].v, rates[i].length(), reach[i], n, c.dt)
                })
                .sum::<f32>();
            if turning_advance(
                motion,
                (n, rates),
                (dt..=dt, 0., depth.min(c.slop - error)),
                shape,
                |_| Ok(last),
                #[cfg(test)]
                work,
            )? >= dt
            {
                return Ok(Some(end));
            }
        }
    }
    Ok(None)
}

/// Per-substep cache of sweeps already certified clear (`Ok(None)`) until either
/// body's flight state changes.
pub(super) struct SweepCache {
    ver: [u16; 64],
    clear: [u32; 128],
}
impl SweepCache {
    #[inline(always)]
    pub(super) fn new() -> Self {
        Self {
            ver: [1; 64],
            clear: [0; 128],
        }
    }
    #[inline(always)]
    pub(super) fn tag(&self, si: usize, ids: [usize; 2], flight: &[Flight]) -> u32 {
        if si < 128
            && (ids[0] | ids[1]) < 64
            && flight[ids[0]].carrier.is_none()
            && flight[ids[1]].carrier.is_none()
        {
            (u32::from(self.ver[ids[0]]) << 16) | u32::from(self.ver[ids[1]])
        } else {
            0
        }
    }
    #[inline(always)]
    pub(super) fn is_clear(&self, si: usize, tag: u32) -> bool {
        tag != 0 && self.clear[si] == tag
    }
    #[inline(always)]
    pub(super) fn mark_clear(&mut self, si: usize, tag: u32) {
        if tag != 0 {
            self.clear[si] = tag;
        }
    }
    #[inline(always)]
    pub(super) fn touch(&mut self, i: usize) {
        if i < 64 {
            self.ver[i] = self.ver[i].wrapping_add(1).max(1);
        }
    }
    #[inline(always)]
    pub(super) fn invalidate_all(&mut self) {
        self.clear.fill(0);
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
    let found = super::search(
        (&bodies, &flight),
        &sweep,
        (d, &()),
        (0., remain, f32::INFINITY, PhysicsConfig::default(), false),
        Limits::default().max_ccd_advances,
        &mut scratch,
        Default::default(),
        (&mut 0, false, &mut [0; 5]),
    )?;
    Ok(found.map(|f| (f.0, matches!(f.1, Event::Impact(_)))))
}
