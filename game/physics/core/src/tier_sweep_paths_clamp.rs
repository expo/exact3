use super::super::*;

/// Minimize the mass-weighted change in centre velocities across every active
/// contact. A mobile partner supplies an equal and opposite impulse.
#[cfg(test)]
pub(super) fn clamp_velocity(
    b: &[Body],
    f: &[Flight],
    ids: [usize; 2],
    n: V,
    changed: &mut Vec<(usize, V)>,
) -> Option<[V; 2]> {
    clamp_velocity_at(b, f, ids, n, changed, |i| Some(b[i].v))
}

pub(in super::super) fn contact_response(
    d: &Derived,
    b: &[Body],
    f: &[Flight],
    ids: [usize; 2],
    n: V,
    clock: f32,
    changed: &mut Vec<(usize, V)>,
) -> Result<Option<[V; 2]>, StepError> {
    if ids
        .into_iter()
        .any(|i| b[i].moving_prescription() || f[i].carrier.is_some())
    {
        return Ok(None);
    }
    let mut refusal = None;
    let response = clamp_velocity_at(b, f, ids, n, changed, |i| {
        match at_time(d, b, f, (i, 0.), clock) {
            Ok((state, ..)) => Some(state.v),
            Err(error) => {
                refusal = Some(error);
                None
            }
        }
    });
    refusal.map_or(Ok(response), Err)
}

pub(super) fn clamp_velocity_at(
    b: &[Body],
    f: &[Flight],
    ids: [usize; 2],
    n: V,
    changed: &mut Vec<(usize, V)>,
    mut carried: impl FnMut(usize) -> Option<V>,
) -> Option<[V; 2]> {
    let inverse = |i: usize| {
        if b[i].dynamic() && !f[i].clamped {
            b[i].mass.inv_mass
        } else {
            0.
        }
    };
    let mut speed = |i: usize| {
        if f[i].carrier.is_some() {
            carried(i)
        } else if f[i].clamped {
            Some(V::ZERO)
        } else {
            Some(b[i].v)
        }
    };
    let inv = ids.map(inverse);
    let v = [speed(ids[0])?, speed(ids[1])?];
    let mass = (n * inv[0] + n * inv[1]).dot(n);
    if n == V::ZERO || inv == [0.; 2] {
        return None;
    }
    let closing = (v[0] - v[1]).dot(n);
    let impulse = closing.max(0.) / mass;
    let first = [v[0] - n * (inv[0] * impulse), v[1] + n * (inv[1] * impulse)];
    if mass.is_normal()
        && closing.is_finite()
        && first
            .iter()
            .all(|&v| array(v).into_iter().all(f32::is_finite))
        && ids.into_iter().enumerate().all(|(end, i)| {
            inv[end] == 0.
                || f[i].planes[..f[i].plane_count].iter().all(|&(axis, j)| {
                    let other = if j == ids[1 - end] {
                        first[1 - end]
                    } else {
                        let Some(v) = speed(j) else { return false };
                        v
                    };
                    axis.dot(first[end] - other) <= 0.
                })
        })
    {
        return Some(first);
    }

    let mut roots = ids.to_vec();
    let mut edges = vec![Plane {
        ends: [0, 1],
        normal: wide_vector(n),
    }];
    let mut i = 0;
    while i < roots.len() {
        let root = roots[i];
        if inverse(root) > 0. {
            for &(axis, partner) in &f[root].planes[..f[root].plane_count] {
                add_plane(&mut roots, &mut edges, i, axis, partner);
            }
        }
        i += 1;
    }
    let origin: Vec<_> = roots
        .iter()
        .map(|&i| speed(i).map(wide_vector))
        .collect::<Option<_>>()?;
    let inverse: Vec<_> = roots.iter().map(|&i| f64::from(inverse(i))).collect();
    let answer = nearest(&origin, &edges, &inverse)?;
    for ((&slot, &velocity), &weight) in roots[2..].iter().zip(&answer[2..]).zip(&inverse[2..]) {
        let velocity = narrow_vector(velocity);
        if weight > 0. && velocity != b[slot].v {
            changed.push((slot, velocity));
        }
    }
    Some([narrow_vector(answer[0]), narrow_vector(answer[1])])
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Plane {
    pub(super) ends: [usize; 2],
    pub(super) normal: wide::Point,
}
impl Plane {
    fn closing(&self, velocities: &[wide::Point]) -> f64 {
        let [i, j] = self.ends;
        (velocities[i] - velocities[j]).dot(self.normal)
    }
}

/// A plane may be reached from either body in its connected component.
fn add_plane(roots: &mut Vec<usize>, edges: &mut Vec<Plane>, i: usize, axis: V, other: usize) {
    let j = roots.iter().position(|&r| r == other).unwrap_or_else(|| {
        roots.push(other);
        roots.len() - 1
    });
    let plane = if i < j {
        Plane {
            ends: [i, j],
            normal: wide_vector(axis),
        }
    } else {
        Plane {
            ends: [j, i],
            normal: wide_vector(-axis),
        }
    };
    if !edges.contains(&plane) {
        edges.push(plane);
    }
}

/// Row adjacency and component storage retained by this session. Fixed
/// supports terminate a component and can border several separate piles.
#[derive(Default)]
pub(in super::super) struct Loads {
    heads: Vec<usize>,
    next: Vec<[usize; 2]>,
    slots: Vec<usize>,
    visited: Vec<bool>,
    roots: Vec<usize>,
    planes: Vec<Plane>,
}

impl Loads {
    #[cfg(test)]
    pub(in super::super) fn held_bytes(&self) -> usize {
        use crate::work_laws::bytes;
        bytes(&self.heads)
            + bytes(&self.next)
            + bytes(&self.slots)
            + bytes(&self.visited)
            + bytes(&self.roots)
            + bytes(&self.planes)
    }
}

/// Relaxation visits contact rows in order. A later row can close a plane
/// again along a column whose placement already exhausted its sweep. Apply
/// the remaining support impulse to the whole loaded component before drift
/// resumes or the island tests its settled speed.
impl Drift {
    /// Whether `relax_held_supports` can change a velocity this substep.
    pub(crate) fn holds_supports(&self) -> bool {
        !self.sweeps.is_empty()
            && self
                .flight
                .iter()
                .any(|f| f.clamped && f.projected && f.carrier.is_none())
    }
    /// `order(k)` is the row visited `k`th, and `loaded(r)` tells whether row
    /// `r` bears load, read where the solver keeps that row's live impulses
    /// and gaps.
    pub(crate) fn relax_held_supports(
        &mut self,
        b: &mut [Body],
        rows: &[Row],
        order: impl Fn(usize) -> usize,
        loaded: impl Fn(usize) -> bool,
    ) {
        if !self.holds_supports() {
            return;
        }
        let Loads {
            heads,
            next,
            slots,
            visited,
            roots,
            planes,
        } = &mut self.loads;
        const END: usize = usize::MAX;
        heads.clear();
        heads.resize(b.len(), END);
        next.resize(rows.len(), [END; 2]);
        slots.clear();
        slots.resize(b.len(), END);
        visited.clear();
        visited.resize(b.len(), false);
        for at in (0..rows.len()).rev() {
            let k = order(at);
            let row = &rows[k];
            if loaded(k)
                && row
                    .ids
                    .iter()
                    .all(|&i| !b[i].moving_prescription() && self.flight[i].carrier.is_none())
            {
                for (e, i) in row.ids.into_iter().enumerate() {
                    next[k][e] = std::mem::replace(&mut heads[i], k);
                }
            }
        }
        for (start, f) in self.flight.iter().enumerate() {
            if !f.clamped || !f.projected || visited[start] || f.carrier.is_some() {
                continue;
            }
            roots.clear();
            planes.clear();
            roots.push(start);
            slots[start] = 0;
            let mut i = 0;
            while i < roots.len() {
                let root = roots[i];
                if b[root].dynamic() {
                    visited[root] = true;
                    let mut k = heads[root];
                    while k != END {
                        let row = &rows[k];
                        let end = usize::from(row.ids[1] == root);
                        let other = row.ids[1 - end];
                        if slots[other] == END {
                            slots[other] = roots.len();
                            roots.push(other);
                        }
                        if !b[other].dynamic() || !visited[other] {
                            planes.push(Plane {
                                ends: row.ids.map(|r| slots[r]),
                                normal: wide_vector(row.n),
                            });
                        }
                        k = next[k][end];
                    }
                }
                i += 1;
            }
            for &k in roots.iter() {
                slots[k] = END;
            }
            if !planes.is_empty() {
                let v: Vec<_> = roots.iter().map(|&k| wide_vector(b[k].v)).collect();
                let inv: Vec<_> = roots
                    .iter()
                    .map(|&k| f64::from(b[k].mass.inv_mass))
                    .collect();
                if let Some(answer) = nearest(&v, planes, &inv) {
                    for (&k, velocity) in roots.iter().zip(answer) {
                        if b[k].dynamic() {
                            b[k].v = narrow_vector(velocity);
                        }
                    }
                }
            }
        }
    }
}

/// A binding plane expressed in the orthonormal basis of the earlier planes
/// and one new direction. All inner products use the inverse mass metric.
struct Binding {
    index: usize,
    axis: Vec<wide::Point>,
    previous: Vec<f64>,
    norm: f64,
    shift: f64,
}

fn bind(
    index: usize,
    plane: Plane,
    origin: &[wide::Point],
    inv: &[f64],
    active: &[Binding],
) -> Result<Binding, Vec<f64>> {
    let [a, b] = plane.ends;
    let mut axis = vec![wide::Point::ZERO; origin.len()];
    axis[a] = plane.normal;
    axis[b] = -plane.normal;
    let mut previous = vec![0.; active.len()];
    // A second pass keeps nearly parallel contact normals orthogonal.
    for _ in 0..2 {
        for (coef, prior) in previous.iter_mut().zip(active) {
            let scale = axis
                .iter()
                .zip(&prior.axis)
                .zip(inv)
                .map(|((n, q), w)| n.dot(*q) * w)
                .sum::<f64>();
            *coef += scale;
            for (n, q) in axis.iter_mut().zip(&prior.axis) {
                *n = *n - *q * scale;
            }
        }
    }
    let norm = axis
        .iter()
        .zip(inv)
        .map(|(n, w)| n.length_squared() * w)
        .sum::<f64>()
        .sqrt();
    if norm <= 32. * f64::EPSILON * ((inv[a] + inv[b]) * plane.normal.length_squared()).sqrt() {
        return Err(previous);
    }
    for n in &mut axis {
        *n = *n / norm;
    }
    let shift = (plane.closing(origin)
        - previous
            .iter()
            .zip(active)
            .map(|(c, q)| c * q.shift)
            .sum::<f64>())
        / norm;
    Ok(Binding {
        index,
        axis,
        previous,
        norm,
        shift,
    })
}

/// Convert coordinates in the orthonormal basis to plane multipliers.
fn back_substitute(v: &mut [f64], active: &[Binding]) {
    for j in (0..v.len()).rev() {
        v[j] /= active[j].norm;
        let multiplier = v[j];
        for (old, c) in v[..j].iter_mut().zip(&active[j].previous) {
            *old -= c * multiplier;
        }
    }
}

fn release(
    active: &mut Vec<Binding>,
    k: usize,
    planes: &[Plane],
    origin: &[wide::Point],
    inv: &[f64],
) -> Option<()> {
    let tail = active.split_off(k);
    for row in tail.into_iter().skip(1) {
        active.push(bind(row.index, planes[row.index], origin, inv, active).ok()?);
    }
    Some(())
}

/// Project onto all inequalities by adding a violated plane to the binding
/// set. A negative multiplier would pull at a contact. Move only until that
/// impulse reaches zero, release its plane, then solve the remaining set.
pub(super) fn nearest(
    origin: &[wide::Point],
    planes: &[Plane],
    inv: &[f64],
) -> Option<Vec<wide::Point>> {
    let mut best = origin.to_vec();
    let mut active = Vec::<Binding>::new();
    let mut impulses = vec![0.; planes.len()];
    // A completed pivot reaches the optimum on one binding subset. There
    // are at most 2^P subsets. Within a pivot each partial step drops a row.
    let subsets = 1usize
        .checked_shl(planes.len().min(usize::BITS as usize) as u32)
        .unwrap_or(usize::MAX);
    for _ in 0..subsets {
        let Some((enter, plane)) = planes.iter().enumerate().find(|(i, p)| {
            let [a, b] = p.ends;
            let tolerance = 64.
                * f64::EPSILON
                * (1.
                    + (0..3)
                        .map(|k| p.normal.0[k].abs() * (best[a].0[k].abs() + best[b].0[k].abs()))
                        .sum::<f64>());
            p.closing(&best) > tolerance && !active.iter().any(|a| a.index == *i)
        }) else {
            return Some(best);
        };
        // A tighter affine plane can have the same mobile direction as
        // one already binding. Transfer its dual impulse up to the first
        // zero multiplier. The primal velocity stays fixed during this step.
        loop {
            match bind(enter, *plane, origin, inv, &active) {
                Ok(row) => {
                    active.push(row);
                    break;
                }
                Err(mut coefficients) => {
                    back_substitute(&mut coefficients, &active);
                    let (k, step) = active
                        .iter()
                        .zip(&coefficients)
                        .enumerate()
                        .filter(|(_, (_, c))| **c > 0.)
                        .map(|(k, (row, c))| (k, impulses[row.index] / c))
                        .min_by(|a, b| a.1.total_cmp(&b.1))?;
                    for (row, c) in active.iter().zip(coefficients) {
                        impulses[row.index] = (impulses[row.index] - step * c).max(0.);
                    }
                    impulses[enter] += step;
                    impulses[active[k].index] = 0.;
                    release(&mut active, k, planes, origin, inv)?;
                }
            }
        }
        loop {
            let mut trial: Vec<_> = active.iter().map(|a| a.shift).collect();
            back_substitute(&mut trial, &active);
            let leaving = active
                .iter()
                .zip(&trial)
                .enumerate()
                .filter(|(_, (_, l))| **l < 0.)
                .map(|(i, (a, l))| {
                    let old = impulses[a.index];
                    (i, old / (old - l))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((leave, fraction)) = leaving {
                for (a, lambda) in active.iter().zip(&trial) {
                    let old = &mut impulses[a.index];
                    *old = (*old + fraction * (lambda - *old)).max(0.);
                }
                impulses[active[leave].index] = 0.;
                release(&mut active, leave, planes, origin, inv)?;
            } else {
                best.copy_from_slice(origin);
                for (a, lambda) in active.iter().zip(trial) {
                    impulses[a.index] = lambda;
                    for ((v, n), w) in best.iter_mut().zip(&a.axis).zip(inv) {
                        *v = *v - *n * (a.shift * w);
                    }
                }
                break;
            }
        }
    }
    None
}
