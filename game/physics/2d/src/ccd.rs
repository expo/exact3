use super::*;

#[derive(Clone, Copy)]
struct Hit(V, Axis, f32);
fn search(
    b: &[Body],
    flight: &[(u32, bool)],
    &(key, ids, _): &Sweep,
    d: &Derived,
    remain: f32,
    budget: u32,
) -> Result<Option<(f32, Option<Hit>, u32)>, StepError> {
    let ends = ids.map(|i| {
        let mut body = b[i];
        if flight[i].1 {
            body.v = V::ZERO;
            body.spin = 0.;
            body.mass.inv_mass = 0.;
            body.mass.inv_inertia = 0.;
        }
        body
    });
    let placed = |b: &Body| d.get(b.id.index).unwrap().parts.placed(b);
    let mut time = 0.;
    let mut tiny = false;
    let eps = 1e-6 * (ends[0].radius + ends[1].radius).max(1.);
    for advances in 0..=budget {
        let [mut a, mut z] = ends;
        for (body, i) in [&mut a, &mut z].into_iter().zip(ids) {
            if !flight[i].1 {
                body.drift(time)?;
            }
        }
        let p = patch(
            &placed(&a).part(key.low_subshape as usize),
            &placed(&z).part(key.high_subshape as usize),
            V::ZERO,
        );
        let Some((sigma, witness)) = p.nearest() else {
            return Ok(None);
        };
        let beta = (-(z.v - a.v).dot(p.n) + a.spin.abs() * a.radius) + z.spin.abs() * z.radius;
        if beta <= 0. || sigma > beta * (remain - time) + eps {
            return Ok(None);
        }
        if sigma <= eps {
            let arms = [witness.a - a.p, witness.b - z.p].map(|r| V::splat(cross(r, p.n)));
            let f = Axis::new(arms, &a, &z);
            let vn = f.speed(&a, &z, p.n).x;
            if vn >= -1e-6 {
                return Ok(None);
            }
            if advances < budget {
                let hit = (f.diag.x > 0. && f.diag.x.is_finite()).then_some(Hit(p.n, f, vn));
                return Ok(Some((time, hit, advances + 1)));
            }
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
    flight: Vec<(u32, bool)>,
}
impl Drift {
    pub fn drift(
        &mut self,
        b: &mut [Body],
        (w, d): (&World, &Derived),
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
                if let Some((t, hit, count)) = search(b, flight, sweep, d, remaining, cap)? {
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
                            if b[y].target.is_some() {
                                let mut end = b[y];
                                end.drift(remaining)?;
                                let q = end.pose.rotation * b[y].pose.rotation.inverse();
                                b[x].p = end.p + rotate(basis(q), b[x].p - b[y].p);
                                b[x].pose.rotation =
                                    canonical_quat((q * b[x].pose.rotation).normalize())?;
                                b[x].rot = basis(b[x].pose.rotation);
                                b[x].drift(0.)?;
                            }
                        }
                    }
                    self.clamped = self
                        .clamped
                        .checked_add(1)
                        .ok_or(StepError::Overflow("clamped CCD"))?;
                }
                Some(Hit(n, f, vn)) => {
                    let k = f.diag.x;
                    let bounce = f32::from(vn < -c.restitution_threshold) * restitution;
                    let impulse = check_finite(-(1. + bounce) * vn / k)?;
                    for (end, i) in ids.into_iter().enumerate() {
                        if flight[i].1 {
                            continue;
                        }
                        let body = &mut b[i];
                        let j = if end == 0 { -impulse } else { impulse };
                        body.v += n * (j * body.mass.inv_mass);
                        body.spin += j * body.mass.inv_inertia * f.arm[end].x;
                        if !body.dynamic() {
                            continue;
                        }
                        let path = bounds(
                            &[body.p, check_vec2(body.p + body.v * remaining)?],
                            body.radius,
                        );
                        let p = d.get(body.id.index).unwrap();
                        d.grid.query(w, path, |e| {
                            self.discovered.extend(d.candidate(p, e.index, path))
                        });
                    }
                    self.impacts.push(Impact {
                        substep: sub,
                        toi_bits: ((h - remaining) / h).to_bits(),
                        low: key.low,
                        high: key.high,
                        low_subshape: key.low_subshape,
                        high_subshape: key.high_subshape,
                        normal: [n.x, n.y, 0.],
                        impulse,
                    });
                    capacity("impacts", self.impacts.len() as u64, l.max_impacts)?;
                }
            }
        }
        Ok(())
    }
}
