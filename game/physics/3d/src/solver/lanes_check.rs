//! The scalar reference of a batched step and its comparison with every pack
//! operation (LLP 1188 D3).

use super::*;

/// A value's bits but a zero's sign and a NaN's payload, which are never
/// observed (D3).
fn same(x: f32) -> u32 {
    if x.is_nan() {
        f32::NAN.to_bits()
    } else {
        norm_zero(x).to_bits()
    }
}
fn vector(v: V) -> [u32; 3] {
    [v.x, v.y, v.z].map(same)
}

/// The batched walk's operations on a pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Prepare,
    Capture,
    Warm,
    Velocity,
    RelaxFirst,
    Relax,
    Refresh,
    Bounce,
}
#[cfg(test)]
impl Op {
    pub(crate) const ALL: [Op; 8] = [
        Op::Prepare,
        Op::Capture,
        Op::Warm,
        Op::Velocity,
        Op::RelaxFirst,
        Op::Relax,
        Op::Refresh,
        Op::Bounce,
    ];
}

/// The scalar reference of a batched step: the step's gathered rows, their
/// points and the bodies, moved by the scalar row operations alone in the
/// batches' order, and by the drift the step applies to the bodies.
/// Nothing in it is read from a pack.
#[derive(Default)]
pub(crate) struct Shadow {
    rows: Vec<Row>,
    points: Vec<RowPoints>,
    bodies: Vec<Body>,
    threshold: f32,
    /// Seed: lane `k` of the first pack that holds it changes after its
    /// first operation `op`.
    pub(crate) seed: Option<(Op, usize)>,
    /// Seed: the change after prepare is to the lane's longest arm.
    pub(crate) reach_seed: bool,
}

/// An approach that has not passed the threshold is never read: bounce
/// reads it past the threshold, and capture tests it for infinity.
fn approach(a: f32, threshold: f32) -> u32 {
    if a < -threshold || a == f32::INFINITY {
        same(a)
    } else {
        0
    }
}

/// The longest arm at each end, as the scalar row's points give it.
fn reach(r: &Row, rp: &RowPoints) -> [f32; 2] {
    let mut reach = [0.0f32; 2];
    for p in &rp.points[..r.count.min(4)] {
        for (e, a) in p.arms.iter().enumerate() {
            reach[e] = reach[e].max(a.x.abs() + a.y.abs() + a.z.abs());
        }
    }
    reach
}

/// Every value a contact row and its points hold for its pack's
/// operations, in the scalar row's form; `support` is each point's
/// support gap, `masses` each end's inverse mass and `reach` each end's
/// longest arm.
fn bits(
    r: &Row,
    rp: &RowPoints,
    (support, masses, reach): ([f32; 4], [f32; 2], [f32; 2]),
    th: f32,
) -> Vec<u32> {
    let mut out = Vec::with_capacity(160);
    for v in [r.n, r.basis[0], r.basis[1]] {
        out.extend(vector(v));
    }
    let soft = r.coeff.unwrap_or(SoftCoeffs::HARD);
    let terms = [
        r.mu,
        r.depth,
        r.restitution,
        rp.support_slop,
        masses[0],
        masses[1],
    ];
    out.extend(terms.map(same));
    out.extend([soft.mass_scale, soft.impulse_scale, soft.bias_rate].map(same));
    out.extend(rp.coupling.map(same));
    out.extend(rp.order.map(u32::from));
    out.extend([r.ids[0] as u32, r.ids[1] as u32, r.count as u32]);
    out.extend([r.swept, r.mu != 0.].map(u32::from));
    for i in 0..r.count.min(4) {
        let p = &rp.points[i];
        for e in 0..2 {
            out.extend(vector(r.anchors[e][i]));
            out.extend(vector(p.arms[e]));
            out.extend(vector(p.wn[e]));
            out.extend(vector(p.wt[0][e]));
            out.extend(vector(p.wt[1][e]));
        }
        out.extend([p.kn, p.kt[0], p.kt[1], p.kt[2], p.gap, support[i]].map(same));
        out.extend([r.j[i], r.t[i][0], r.t[i][1]].map(same));
        out.push(approach(p.approach, th));
        out.extend([p.closing_gap, p.responded].map(u32::from));
    }
    out.extend(reach.map(same));
    out
}

/// Lane `k` of a pack in the scalar row's form, over the row it was filled
/// from, with each point's support gap and each end's inverse mass.
fn lane(pack: &Pack, aux: &PackAux, k: usize, row: &Row) -> (Row, RowPoints, [f32; 4], [f32; 2]) {
    let mut r = *row;
    let mut rp = RowPoints::default();
    let count = aux.counts[k] as usize;
    let on = |c: bool| u32::from(c).wrapping_neg();
    let masks = (0..2).all(|s| {
        pack.stage[s][k] == on(count > 2 * s) && pack.same[s][k] == on(count == 2 * s + 1)
    }) && (0..4).all(|p| pack.has[p][k] == on(p < count));
    let last = count.max(1) - 1;
    let slots = (0..4).all(|s| pack.slot[k][s] == pack.order[k][s.min(last)]);
    r.count = if masks && slots { count } else { usize::MAX };
    rp.support_slop = aux.support_slop.0[k];
    rp.order = pack.order[k];
    rp.coupling = [pack.coupling[0].0[k], pack.coupling[1].0[k]];
    r.n = pack.normal.lane(k);
    r.basis = [pack.basis[0].lane(k), pack.basis[1].lane(k)];
    r.mu = pack.mu.0[k];
    if (pack.rough[k] != 0) != (r.mu != 0.) {
        r.count = usize::MAX;
    }
    r.swept = pack.swept[k] != 0;
    r.depth = pack.depth.0[k];
    r.restitution = aux.restitution[k];
    r.coeff = Some(SoftCoeffs {
        mass_scale: pack.mass_scale.0[k],
        impulse_scale: pack.impulse_scale.0[k],
        bias_rate: pack.bias_rate.0[k],
    });
    if row.coeff.is_none() && r.coeff == Some(SoftCoeffs::HARD) {
        r.coeff = None;
    }
    r.ids = [0, 1].map(|e| pack.ends[e][k] as usize);
    let masses = [0, 1].map(|e| pack.inverse[e].0[k]);
    let mut support = [0.; 4];
    for p in 0..count.min(4) {
        r.t[p] = [pack.t[p][0].0[k], pack.t[p][1].0[k]];
        let f = &pack.points[p];
        for e in 0..2 {
            rp.points[p].wt[0][e] = f.wt[0][e].lane(k);
            rp.points[p].wt[1][e] = f.wt[1][e].lane(k);
        }
        rp.points[p].kt = [f.kt[0].0[k], f.kt[1].0[k], f.kt[2].0[k]];
    }
    for s in 0..count.min(4) {
        let at = pack.slot[k][s] as usize;
        let held = &pack.slots[s];
        r.j[at] = pack.j[s].0[k];
        for e in 0..2 {
            r.anchors[e][at] = aux.anchors[s][e].lane(k);
        }
        let point = &mut rp.points[at];
        point.arms = [held.arms[0].lane(k), held.arms[1].lane(k)];
        point.wn = [held.wn[0].lane(k), held.wn[1].lane(k)];
        point.kn = held.kn.0[k];
        point.gap = aux.raw_gap[s].0[k];
        point.closing_gap = aux.closing_gap[s][k] != 0;
        point.approach = aux.approach[k][s];
        point.responded = pack.responded[s][k] != 0;
        support[at] = pack.gap[s].0[k];
    }
    (r, rp, support, masses)
}

impl Shadow {
    /// Take the step's gathered rows and bodies before any is prepared.
    pub(crate) fn begin(&mut self, rows: &[Row], b: &[Body], c: PhysicsConfig) {
        self.rows.clear();
        self.rows.extend_from_slice(rows);
        self.points.clear();
        self.points.resize(rows.len(), RowPoints::default());
        self.bodies.clear();
        self.bodies.extend_from_slice(b);
        self.threshold = c.restitution_threshold;
    }

    fn want(&self, i: usize) -> Vec<u32> {
        let (r, rp) = (&self.rows[i], &self.points[i]);
        let support = core::array::from_fn(|p| Row::support_gap(rp, p));
        let masses = r.ids.map(|id| self.bodies[id].mass.inv_mass);
        bits(r, rp, (support, masses, reach(r, rp)), self.threshold)
    }

    /// Run `scalar` on the reference's rows of group `g`, then compare its
    /// pack, or its lone row, and its bodies; `visits` is what the group's
    /// operation counted.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::solver) fn group(
        &mut self,
        op: Op,
        g: &Group,
        (packs, aux, rows, points): (&mut [Pack], &mut [PackAux], &[Row], &[RowPoints]),
        vels: &mut [BodyVel],
        visits: u64,
        mut scalar: impl FnMut(&mut Row, &mut RowPoints, &mut [Body]) -> u64,
    ) {
        let mut counted = 0;
        for &i in g.rows() {
            counted += scalar(&mut self.rows[i], &mut self.points[i], &mut self.bodies);
        }
        assert_eq!(
            counted, visits,
            "{op:?}: visits differ from the scalar rows"
        );
        let p = g.pack as usize;
        if g.lanes {
            let (pack, aux) = (&mut packs[p], &mut aux[p]);
            self.perturb(op, pack, aux, vels);
            assert!(pack.len as usize == g.rows().len(), "{op:?}: pack length");
            for (k, &i) in g.rows().iter().enumerate() {
                let (r, rp, support, masses) = lane(pack, aux, k, &rows[i]);
                let terms = (support, masses, aux.max_arm[k]);
                let got = bits(&r, &rp, terms, self.threshold);
                assert!(
                    aux.rows[k] as usize == i && got == self.want(i),
                    "{op:?}: lane {k} of row {i} differs from the scalar row"
                );
            }
        } else {
            let (i, rp) = (g.rows[0], &points[p]);
            let support = core::array::from_fn(|q| Row::support_gap(rp, q));
            let masses = rows[i].ids.map(|id| self.bodies[id].mass.inv_mass);
            let terms = (support, masses, reach(&rows[i], rp));
            let got = bits(&rows[i], rp, terms, self.threshold);
            assert!(
                got == self.want(i),
                "{op:?}: row {i} differs from the scalar row"
            );
        }
        for &i in g.rows() {
            for id in self.rows[i].ids {
                self.body(op, id, vels);
            }
        }
    }

    fn body(&self, op: Op, id: usize, vels: &[BodyVel]) {
        let (body, got) = (&self.bodies[id], vels[id]);
        assert!(
            [body.v, body.spin].map(vector) == [got.v, got.spin].map(vector),
            "{op:?}: body {id} differs from the scalar rows"
        );
    }

    /// Every body's velocity against the reference.
    pub(crate) fn bodies(&self, op: Op, vels: &[BodyVel]) {
        for id in 0..self.bodies.len() {
            self.body(op, id, vels);
        }
    }

    /// The step's acceleration of every body, then every body compared.
    pub(crate) fn accelerate(&mut self, g: V, h: f32, vels: &[BodyVel]) {
        for body in &mut self.bodies {
            body.accelerate(g, h);
        }
        self.bodies(Op::Velocity, vels);
    }

    /// The bodies after the step's drift, which the reference shares.
    pub(crate) fn drifted(&mut self, b: &[Body]) {
        self.bodies.clear();
        self.bodies.extend_from_slice(b);
    }

    /// The held supports' relaxation on the reference's rows and bodies.
    pub(crate) fn held(&mut self, ccd: &mut crate::ccd::Drift, vels: &[BodyVel]) {
        let (rows, points) = (&self.rows, &self.points);
        let load = |r: usize| rows[r].bears_load(&points[r]);
        ccd.relax_held_supports(&mut self.bodies, rows, |k| k, load);
        self.bodies(Op::Bounce, vels);
    }

    /// The impulses the step leaves in its rows.
    pub(crate) fn finish(&self, rows: &[Row]) {
        for (i, (got, want)) in rows.iter().zip(&self.rows).enumerate() {
            let held = |r: &Row| (r.j.map(same), r.t.map(|t| t.map(same)));
            assert!(held(got) == held(want), "row {i} keeps other impulses");
        }
    }

    fn perturb(&mut self, op: Op, pack: &mut Pack, aux: &mut PackAux, vels: &mut [BodyVel]) {
        let Some((seeded, k)) = self.seed else {
            return;
        };
        if seeded != op || k >= pack.len as usize {
            return;
        }
        self.seed = None;
        let flip = |x: &mut f32| *x = f32::from_bits(x.to_bits() ^ 1);
        match op {
            Op::Prepare if self.reach_seed => flip(&mut aux.max_arm[k][0]),
            Op::Prepare => flip(&mut pack.slots[0].kn.0[k]),
            Op::Refresh => flip(&mut aux.raw_gap[0].0[k]),
            Op::Capture => aux.closing_gap[0][k] = !aux.closing_gap[0][k],
            Op::Warm => flip(&mut pack.t[0][0].0[k]),
            Op::Velocity | Op::RelaxFirst | Op::Relax => flip(&mut pack.j[0].0[k]),
            Op::Bounce => flip(&mut vels[pack.ends[1][k] as usize].v.x),
        }
    }
}
