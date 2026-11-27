use super::*;

#[derive(Clone, Copy)]
struct Hit(V, [V; 2], f32, f32);
fn search(
    b: &[Body],
    flight: &[(u32, bool)],
    &(key, ids, _): &Sweep,
    d: &Derived,
    remain: f32,
    budget: u32,
    scratch: &mut GeoScratch,
) -> Result<Option<(f32, Option<Hit>, u32)>, StepError> {
    let ends = ids.map(|i| {
        let mut body = b[i];
        if flight[i].1 {
            body.v = V::ZERO;
            body.spin = V::ZERO;
            body.mass.inv_mass = 0.;
            body.inertia = [0.; 6];
        }
        body
    });
    let low = d.body(key.low).unwrap();
    let high = d.body(key.high).unwrap();
    let mut time = 0.;
    let mut tiny = false;
    let radii = [low.body.radius, high.body.radius];
    let eps = 1e-6 * (radii[0] + radii[1]).max(1.);
    for advances in 0..=budget {
        let [mut a, mut z] = ends;
        for (body, i) in [&mut a, &mut z].into_iter().zip(ids) {
            if !flight[i].1 {
                body.drift(time)?;
            }
        }
        let p = patch(
            &low.parts.placed(&a).part(key.low_subshape as usize),
            &high.parts.placed(&z).part(key.high_subshape as usize),
            V::ZERO,
            scratch,
        );
        let Some((upper, witness)) = p.nearest() else {
            return Ok(None);
        };
        let sigma = p.lower_bound.unwrap_or(upper);
        let motion = |b: &Body, r: f32| {
            if b.target.is_some() {
                (b.prescribed_linear, r + vec3(b.mass.local_centre).length())
            } else {
                (b.v, r)
            }
        };
        let (va, ra) = motion(&a, radii[0]);
        let (vz, rz) = motion(&z, radii[1]);
        let beta = (-(vz - va).dot(p.n) + a.spin.length() * ra) + z.spin.length() * rz;
        if beta <= 0. || sigma > beta * (remain - time) + eps {
            return Ok(None);
        }
        if upper <= eps {
            let arms = [witness.a - a.p, witness.b - z.p];
            let vn = relative(&a, &z, arms).dot(p.n);
            if vn >= -1e-6 {
                return Ok(None);
            }
            if advances < budget {
                let k = effective(&a, &z, arms, p.n, p.n);
                let hit = (k > 0. && k.is_finite()).then_some(Hit(p.n, arms, vn, k));
                return Ok(Some((time, hit, advances + 1)));
            }
        }
        if sigma <= 0. {
            return Ok(Some((time, None, advances)));
        }
        let dt = (sigma / beta).min(remain - time);
        if advances == budget || beta <= 1e-6 || tiny || time + dt == time {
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
    geometry: GeoScratch,
    flight: Vec<(u32, bool)>,
}
impl Drift {
    pub fn drift(
        &mut self,
        b: &mut [Body],
        (_, d): (&World, &Derived),
        sub: u32,
        c: PhysicsConfig,
        l: Limits,
    ) -> Result<(), StepError> {
        let h = c.dt / c.substeps as f32;
        if self.sweeps.is_empty() {
            for b in b {
                b.drift(h)?;
            }
            return Ok(());
        }
        let mut remaining = h;
        let flight = &mut self.flight;
        flight.clear();
        flight.resize(b.len(), (0, false));

        while remaining > 0. {
            let mut first: Option<(f32, Option<Hit>, &Sweep, u32)> = None;
            for sweep in &self.sweeps {
                let [a, z] = sweep.1.map(|i| flight[i]);
                if a.1 && z.1 {
                    continue;
                }
                let cap = l.max_ccd_advances - a.0.max(z.0);
                if let Some((t, hit, count)) =
                    search(b, flight, sweep, d, remaining, cap, &mut self.geometry)?
                {
                    if first.as_ref().is_none_or(|&(best, ..)| t < best) {
                        first = Some((t, hit, sweep, count));
                    }
                }
            }
            let dt = first.as_ref().map_or(remaining, |e| e.0);
            for (i, b) in b.iter_mut().enumerate() {
                if !flight[i].1 {
                    b.drift(dt)?;
                }
            }
            remaining -= dt;
            let Some((_, hit, &(key, ids, restitution), count)) = first else {
                break;
            };
            for i in ids {
                if b[i].dynamic() && !flight[i].1 {
                    flight[i].0 += count;
                }
            }
            match hit {
                None => {
                    let [i, j] = ids;
                    for (x, y) in [(i, j), (j, i)] {
                        if b[x].dynamic() && !flight[x].1 {
                            flight[x] = (0, true);
                            b[x].wake = true;
                            if b[y].target.is_some() {
                                let mut end = b[y];
                                end.drift(remaining)?;
                                let q = end.pose.rotation * b[y].pose.rotation.inverse();
                                b[x].p = end.p + q.rotate(b[x].p - b[y].p);
                                b[x].pose.rotation =
                                    canonical_quat((q * b[x].pose.rotation).normalize())?;
                                b[x].rot = b[x].pose.rotation;
                                b[x].drift(0.)?;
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
                        if flight[i].1 {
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
                        toi_bits: ((h - remaining) / h).to_bits(),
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
        Ok(())
    }
}
