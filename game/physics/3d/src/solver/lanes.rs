//! The solver passes over the contact rows of one batch, `L` rows at a time
//! (LLP 1188 D3). Each pack owns its impulses, gaps and held terms in lanes, and
//! reads and writes compact body velocity and pose arrays, so substeps touch no
//! `Row` or `Body` table. Each lane performs the scalar row's binary32 operations
//! in its order; a select stands for each branch, an inactive lane writes nothing,
//! and a lane divides only where its row divides (D2).
// Lanes index several parallel arrays by one lane or slot index, and a negated
// comparison keeps a NaN on the conservative side.
#![allow(clippy::needless_range_loop, clippy::neg_cmp_op_on_partial_ord)]
use super::*;
use core::ops::{Add, Sub};
pub(crate) use exact_game_physics_core::lanes::L;
use exact_game_physics_core::lanes::*;

/// A vector in lanes.
#[derive(Clone, Copy, Default)]
struct W {
    x: F,
    y: F,
    z: F,
}
impl Add for W {
    type Output = W;
    #[inline(always)]
    fn add(self, o: W) -> W {
        W {
            x: self.x + o.x,
            y: self.y + o.y,
            z: self.z + o.z,
        }
    }
}
impl Sub for W {
    type Output = W;
    #[inline(always)]
    fn sub(self, o: W) -> W {
        W {
            x: self.x - o.x,
            y: self.y - o.y,
            z: self.z - o.z,
        }
    }
}
impl W {
    const ZERO: W = W {
        x: ZERO,
        y: ZERO,
        z: ZERO,
    };
    #[inline(always)]
    fn lane(self, k: usize) -> V {
        V::new(self.x.0[k], self.y.0[k], self.z.0[k])
    }
    #[inline(always)]
    fn dot(self, o: W) -> F {
        ZERO + self.x * o.x + self.y * o.y + self.z * o.z
    }
    #[inline(always)]
    fn cross(self, o: W) -> W {
        W {
            x: self.y * o.z - self.z * o.y,
            y: self.z * o.x - self.x * o.z,
            z: self.x * o.y - self.y * o.x,
        }
    }
    #[inline(always)]
    fn scale(self, s: F) -> W {
        W {
            x: self.x * s,
            y: self.y * s,
            z: self.z * s,
        }
    }
    #[inline(always)]
    fn select(m: M, a: W, b: W) -> W {
        W {
            x: select(m, a.x, b.x),
            y: select(m, a.y, b.y),
            z: select(m, a.z, b.z),
        }
    }
}

#[inline(always)]
fn put_w(w: &mut W, k: usize, v: V) {
    (w.x.0[k], w.y.0[k], w.z.0[k]) = (v.x, v.y, v.z);
}

const ALL_ON: M = [!0; L];
const ALL_OFF: M = [0; L];

impl W {
    #[inline]
    fn gather(f: impl Fn(usize) -> V) -> W {
        let v = std::array::from_fn::<_, L, _>(f);
        W {
            x: F(v.map(|v| v.x)),
            y: F(v.map(|v| v.y)),
            z: F(v.map(|v| v.z)),
        }
    }

    #[inline]
    fn rotate(self, q: W, w: F) -> W {
        let t = q.cross(self).scale(F::splat(2.));
        self + t.scale(w) + q.cross(t)
    }

    #[inline]
    fn response(self, [xx, yy, zz, xy, xz, yz]: [F; 6]) -> W {
        let dot = |x, y, z| {
            let value = W { x, y, z }.dot(self);
            select(value.eq(ZERO), ZERO, value)
        };
        W {
            x: dot(xx, xy, xz),
            y: dot(xy, yy, yz),
            z: dot(xz, yz, zz),
        }
    }
}

/// Four witnesses in the same frame can transform their anchors together.
pub(crate) fn anchors(points: [V; 4], centre: V, inverse: Quat) -> [V; 4] {
    let v = W::gather(|k| points[k] - centre).rotate(
        W::gather(|_| V::new(inverse.x, inverse.y, inverse.z)),
        F::splat(inverse.w),
    );
    std::array::from_fn(|i| v.lane(i))
}

/// The two bodies of each lane.
struct Ends {
    v: [W; 2],
    spin: [W; 2],
}
impl Ends {
    #[inline(always)]
    fn load(ends: &[[u32; L]; 2], vels: &[BodyVel]) -> Self {
        let mut out = Self {
            v: [W::ZERO; 2],
            spin: [W::ZERO; 2],
        };
        for e in 0..2 {
            for k in 0..L {
                let b = vels[ends[e][k] as usize];
                put_w(&mut out.v[e], k, b.v);
                put_w(&mut out.spin[e], k, b.spin);
            }
        }
        out
    }
    #[inline(always)]
    fn store(&self, ends: &[[u32; L]; 2], len: usize, vels: &mut [BodyVel]) {
        for k in 0..len {
            for e in 0..2 {
                let body = &mut vels[ends[e][k] as usize];
                body.v = self.v[e].lane(k);
                body.spin = self.spin[e].lane(k);
            }
        }
    }
    #[inline(always)]
    fn relative(&self, [ra, rb]: [W; 2]) -> W {
        (self.v[1] + self.spin[1].cross(rb)) - (self.v[0] + self.spin[0].cross(ra))
    }
    /// `push` in lanes: only the lanes `on` change.
    #[inline(always)]
    fn push(&mut self, inv_mass: [F; 2], on: M, p: W, w: [W; 2]) {
        self.v[0] = W::select(on, self.v[0] - p.scale(inv_mass[0]), self.v[0]);
        self.spin[0] = W::select(on, self.spin[0] - w[0], self.spin[0]);
        self.v[1] = W::select(on, self.v[1] + p.scale(inv_mass[1]), self.v[1]);
        self.spin[1] = W::select(on, self.spin[1] + w[1], self.spin[1]);
    }
}

/// A pair stage point's held terms.
#[derive(Clone, Copy, Default)]
struct Held {
    arms: [W; 2],
    wn: [W; 2],
    kn: F,
}
/// A point's held friction terms (arms are shared with `slots`).
#[derive(Clone, Copy, Default)]
struct Friction {
    wt: [[W; 2]; 2],
    kt: [F; 3],
}

/// Auxiliary per-pack state touched only by refresh, capture, bounce and writeback,
/// kept out of `Pack` so warm, velocity and relaxation passes never stream it.
#[derive(Clone, Copy, Default)]
pub(crate) struct PackAux {
    pub(crate) rows: [u32; L],
    counts: [u8; L],
    /// Each slot's anchors in its two root frames, in lanes.
    anchors: [[W; 2]; 4],
    raw_gap: [[f32; 4]; L],
    support_slop: [f32; L],
    restitution: [f32; L],
    approach: [[f32; 4]; L],
    closing_gap: [[bool; 4]; L],
    max_arm: [[f32; 2]; L],
    bounced: bool,
    has_closing: bool,
    pub(crate) may_bounce: bool,
}

/// The hot terms and live impulses of up to `L` contact rows of one batch, in
/// lanes. A lane with no row repeats the first row's indices and is never active.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pack {
    pub(crate) len: u8,
    uniform_order: bool,
    common_order: [u8; 4],
    ends: [[u32; L]; 2],
    /// Slot `s` of lane `k` holds natural point `slot[k][s]`, `order[min(s, count - 1)]`.
    slot: [[u8; 4]; L],
    /// Natural point `p` of lane `k` sits in slot `order[k][p]` (for `p < count`).
    order: [[u8; 4]; L],
    inverse: [F; 2],
    /// Lanes with a pair stage, lanes whose stage has one point, lanes with a point.
    stage: [M; 2],
    same: [M; 2],
    has: [M; 4],
    normal: W,
    basis: [W; 2],
    mu: F,
    rough: M,
    swept: M,
    mass_scale: F,
    impulse_scale: F,
    bias_rate: F,
    depth: F,
    coupling: [F; 2],
    slots: [Held; 4],
    points: [Friction; 4],
    /// Live solver state owned by the pack across substeps: impulses and support gaps.
    pub(crate) j: [F; 4],
    t: [[F; 2]; 4],
    gap: [F; 4],
    responded: [M; 4],
    /// How often this step prepared, warmed and solved the pack whole.
    #[cfg(test)]
    pub(crate) whole: [u32; 3],
}

impl Pack {
    fn headers(
        &mut self,
        aux: &mut PackAux,
        rows: &[Row],
        group: &[usize],
        rps: &[RowPoints],
        b: &[Body],
    ) {
        let len = group.len();
        debug_assert!(len <= L && group.iter().all(|&i| rows[i].joint.is_none()));
        self.len = len as u8;
        aux.bounced = false;
        aux.has_closing = false;
        aux.may_bounce = false;
        #[cfg(test)]
        {
            self.whole = [0; 3];
        }
        let on = |c: bool| u32::from(c).wrapping_neg();

        for k in 0..L {
            let real = k < len;
            let src = if real { k } else { 0 };
            let index = group[src];
            let row = &rows[index];
            let rp = &rps[src];
            let count = if real { row.count } else { 0 };
            aux.rows[k] = index as u32;
            aux.counts[k] = count as u8;
            for e in 0..2 {
                self.ends[e][k] = row.ids[e] as u32;
                self.inverse[e].0[k] = b[row.ids[e]].mass.inv_mass;
            }
            let last = row.count.max(1) - 1;
            for s in 0..4 {
                let pi = rp.order[s.min(last)] as usize;
                self.slot[k][s] = pi as u8;
                self.order[k][s] = rp.order[s];
            }
            for s in 0..2 {
                self.stage[s][k] = on(count > 2 * s);
                self.same[s][k] = on(count == 2 * s + 1);
            }
            for p in 0..4 {
                self.has[p][k] = on(p < count);
                self.t[p][0].0[k] = row.t[p][0];
                self.t[p][1].0[k] = row.t[p][1];
            }
            put_w(&mut self.normal, k, row.n);
            put_w(&mut self.basis[0], k, row.basis[0]);
            put_w(&mut self.basis[1], k, row.basis[1]);
            self.mu.0[k] = row.mu;
            self.rough[k] = on(row.mu != 0.);
            self.swept[k] = on(row.swept);
            let soft = row.coeff.unwrap_or(SoftCoeffs::HARD);
            self.mass_scale.0[k] = soft.mass_scale;
            self.impulse_scale.0[k] = soft.impulse_scale;
            self.bias_rate.0[k] = soft.bias_rate;
            self.depth.0[k] = row.depth;
            aux.restitution[k] = row.restitution;
        }
        self.common_order = self.order[0];
        self.uniform_order = (1..len).all(|k| self.order[k] == self.common_order);
    }

    /// Prepare a full pack with a shared point permutation directly in solve order.
    /// Mass terms and rotations follow the scalar row, including its dot-product rounding.
    pub(super) fn prepare_four(
        &mut self,
        aux: &mut PackAux,
        rows: &[Row],
        g: &[usize],
        rps: &[RowPoints],
        bodies: &[Body],
        slop: f32,
    ) -> bool {
        if g.len() != L
            || !g
                .iter()
                .enumerate()
                .all(|(k, &i)| rows[i].count == 4 && rps[k].order == rps[0].order)
        {
            return false;
        }
        self.headers(aux, rows, g, rps, bodies);
        let row: [&Row; L] = std::array::from_fn(|k| &rows[g[k]]);
        let ends = [0, 1].map(|e| row.map(|r| &bodies[r.ids[e]]));
        let pos = ends.map(|b| W::gather(|k| b[k].p));
        let rot = ends.map(|b| {
            W::gather(|k| {
                let q = b[k].rot;
                V::new(q.x, q.y, q.z)
            })
        });
        let w = ends.map(|b| F(b.map(|b| b.rot.w)));
        let inertia = ends.map(|b| std::array::from_fn(|j| F(b.map(|b| b.inertia[j]))));
        let inverse = self.inverse[0] + self.inverse[1];
        let normal = self.normal;
        let [t, u] = self.basis;
        let thin = mask(|k| row[k].thin);
        let rough = self.mu.gt(ZERO);
        let rest = F(row.map(|r| r.rest));
        let mut max_arm = [ZERO; 2];
        let mut near = ALL_OFF;
        let mut raw = [ZERO; 4];
        let mut previous = [W::ZERO; 2];
        for (s, &pi) in self.common_order.iter().enumerate() {
            let pi = usize::from(pi);
            let local = [0, 1].map(|e| W::gather(|k| row[k].anchors[e][pi]));
            aux.anchors[s] = local;
            let arms = [0, 1].map(|e| local[e].rotate(rot[e], w[e]));
            for e in 0..2 {
                let v = arms[e];
                let l1 = each(|k| v.x.0[k].abs() + v.y.0[k].abs() + v.z.0[k].abs());
                max_arm[e] = each(|k| max_arm[e].0[k].max(l1.0[k]));
            }
            let cross = |d| arms.map(|a| a.cross(d));
            let respond = |r: [W; 2]| [0, 1].map(|e| r[e].response(inertia[e]));
            let mass = |u: W, ru: [W; 2], v: W, rv: [W; 2]| {
                (inverse * u.dot(v) + ru[0].dot(rv[0])) + ru[1].dot(rv[1])
            };
            let rn = cross(normal);
            let wn = respond(rn);
            self.slots[s] = Held {
                arms,
                wn,
                kn: mass(normal, rn, normal, wn),
            };
            if s % 2 == 0 {
                previous = rn;
            } else {
                self.coupling[s / 2] = (inverse + previous[0].dot(wn[0])) + previous[1].dot(wn[1]);
            }
            let mut f = Friction::default();
            if rough != ALL_OFF {
                let (rt, ru) = (cross(t), cross(u));
                let wt = [respond(rt), respond(ru)];
                let xx = mass(t, rt, t, wt[0]);
                let xy = mass(t, rt, u, wt[1]);
                let yy = mass(u, ru, u, wt[1]);
                f = Friction {
                    wt,
                    kt: [xx, xy, yy],
                };
                if thin != ALL_OFF {
                    let k = each(|i| xx.0[i].max(yy.0[i]) + xy.0[i].abs());
                    f.kt = [
                        select(thin, k, xx),
                        select(thin, ZERO, xy),
                        select(thin, k, yy),
                    ];
                }
                if rough != ALL_ON {
                    f.wt = f.wt.map(|pair| pair.map(|x| W::select(rough, x, W::ZERO)));
                    f.kt = f.kt.map(|v| select(rough, v, ZERO));
                }
            }
            self.points[pi] = f;
            raw[s] = ((pos[1] - pos[0]) + (arms[1] - arms[0])).dot(normal) - rest;
            near = or(near, raw[s].le(F::splat(slop)));
            self.j[s] = F(row.map(|r| r.j[pi]));
        }
        let support = select(
            and(self.swept, near),
            F::splat(slop),
            select(thin, F::splat(f32::EPSILON), ZERO),
        );
        aux.support_slop = support.0;
        for (s, raw) in raw.into_iter().enumerate() {
            self.gap[s] = select(and(raw.gt(ZERO), raw.le(support)), ZERO, raw);
            for k in 0..L {
                aux.raw_gap[k][s] = raw.0[k];
            }
        }
        aux.max_arm = std::array::from_fn(|k| max_arm.map(|v| v.0[k]));
        self.responded = [ALL_OFF; 4];
        aux.closing_gap = [[false; 4]; L];
        aux.approach = [[0.; 4]; L];
        #[cfg(test)]
        {
            self.whole[0] += 1;
        }
        true
    }
}
impl Pack {
    /// Pack already-prepared contact rows into `self` and `aux`.
    /// Callers prepare the group's rows into stack-local `rps` right before
    /// this call so all four stay resident in L1 cache while transposing.
    #[inline(never)]
    pub(crate) fn fill(
        &mut self,
        aux: &mut PackAux,
        rows: &[Row],
        group: &[usize],
        rps: &[RowPoints],
        b: &[Body],
    ) {
        self.headers(aux, rows, group, rps, b);
        let on = |c: bool| u32::from(c).wrapping_neg();
        for k in 0..L {
            let src = if k < group.len() { k } else { 0 };
            let (row, rp) = (&rows[group[src]], &rps[src]);
            let sl = self.slot[k].map(usize::from);
            for s in 0..2 {
                self.coupling[s].0[k] = rp.coupling[s];
            }
            aux.support_slop[k] = rp.support_slop;
            let mut max_arm = [0.0f32; 2];
            for s in 0..4 {
                let pi = sl[s];
                let (p, held) = (&rp.points[pi], &mut self.slots[s]);
                for e in 0..2 {
                    put_w(&mut held.arms[e], k, p.arms[e]);
                    put_w(&mut held.wn[e], k, p.wn[e]);
                    put_w(&mut aux.anchors[s][e], k, row.anchors[e][pi]);
                    let l1 = p.arms[e].x.abs() + p.arms[e].y.abs() + p.arms[e].z.abs();
                    max_arm[e] = max_arm[e].max(l1);
                }
                held.kn.0[k] = p.kn;
                self.j[s].0[k] = row.j[pi];
                aux.raw_gap[k][s] = p.gap;
                self.gap[s].0[k] = Row::support_gap(rp, pi);
                self.responded[s][k] = on(p.responded);
                aux.approach[k][s] = p.approach;
                aux.closing_gap[k][s] = p.closing_gap;
            }
            aux.max_arm[k] = max_arm;
            for (p, f) in rp.points.iter().zip(&mut self.points) {
                for e in 0..2 {
                    put_w(&mut f.wt[0][e], k, p.wt[0][e]);
                    put_w(&mut f.wt[1][e], k, p.wt[1][e]);
                }
                for q in 0..3 {
                    f.kt[q].0[k] = p.kt[q];
                }
            }
        }
    }

    /// Cold gather for `warm_slot` when lanes in a pack have differing point orders.
    #[cold]
    #[inline(never)]
    fn gather_warm_slot(&mut self, s: usize, open: M) -> (F, F, [W; 2], [W; 2]) {
        let (mut jt, mut ju) = (ZERO, ZERO);
        let (mut wt0, mut wt1) = ([W::ZERO; 2], [W::ZERO; 2]);
        for k in 0..L {
            let pt = self.slot[k][s] as usize;
            if open[k] != 0 {
                self.t[pt][0].0[k] = 0.;
                self.t[pt][1].0[k] = 0.;
            }
            jt.0[k] = self.t[pt][0].0[k];
            ju.0[k] = self.t[pt][1].0[k];
            let f = &self.points[pt];
            for e in 0..2 {
                put_w(&mut wt0[e], k, f.wt[0][e].lane(k));
                put_w(&mut wt1[e], k, f.wt[1][e].lane(k));
            }
        }
        (jt, ju, wt0, wt1)
    }

    #[inline]
    fn four_point_pack(&self) -> bool {
        self.has[3] == ALL_ON && self.uniform_order
    }

    #[inline(always)]
    fn warm_slot<const FULL: bool>(&mut self, s: usize, active: M) -> (W, [W; 2]) {
        let open = and(active, self.gap[s].gt(ZERO));
        if open != ALL_OFF && self.swept != ALL_OFF {
            self.j[s] = select(and(open, self.swept), ZERO, self.j[s]);
        }
        let (jt, ju, wt0, wt1) = if FULL || self.uniform_order {
            let pt = self.common_order[s] as usize;
            if open != ALL_OFF {
                self.t[pt][0] = select(open, ZERO, self.t[pt][0]);
                self.t[pt][1] = select(open, ZERO, self.t[pt][1]);
            }
            let f = &self.points[pt];
            (self.t[pt][0], self.t[pt][1], f.wt[0], f.wt[1])
        } else {
            self.gather_warm_slot(s, open)
        };
        let jn = self.j[s];
        let [t_dir, u_dir] = self.basis;
        let dp = (self.normal.scale(jn) + t_dir.scale(jt)) + u_dir.scale(ju);
        let dm0 = (self.slots[s].wn[0].scale(jn) + wt0[0].scale(jt)) + wt1[0].scale(ju);
        let dm1 = (self.slots[s].wn[1].scale(jn) + wt0[1].scale(jt)) + wt1[1].scale(ju);
        (dp, [dm0, dm1])
    }

    /// Warm-start impulses for this pack's rows in lanes, matching `Row::warm` bit for bit.
    #[inline(never)]
    pub(crate) fn warm(&mut self, vels: &mut [BodyVel]) {
        if self.four_point_pack() {
            self.warm_points::<true>(vels);
        } else {
            self.warm_points::<false>(vels);
        }
    }

    #[inline(never)]
    fn warm_points<const FULL: bool>(&mut self, vels: &mut [BodyVel]) {
        #[cfg(test)]
        {
            self.whole[1] += u32::from(FULL);
        }
        let mut ends = Ends::load(&self.ends, vels);
        for stage in 0..2 {
            let act = if FULL { ALL_ON } else { self.stage[stage] };
            if act == ALL_OFF {
                continue;
            }
            let same = if FULL { ALL_OFF } else { self.same[stage] };
            let (mut sum, mut m) = self.warm_slot::<FULL>(2 * stage, act);
            let active1 = and(act, not(same));
            if active1 != ALL_OFF {
                let (dp1, dm1) = self.warm_slot::<FULL>(2 * stage + 1, active1);
                sum = W::select(same, sum, sum + dp1);
                m[0] = W::select(same, m[0], m[0] + dm1[0]);
                m[1] = W::select(same, m[1], m[1] + dm1[1]);
            }
            ends.push(self.inverse, act, sum, m);
        }
        ends.store(&self.ends, if FULL { L } else { self.len as usize }, vels);
    }

    /// Refresh contact gaps from compact `poses`, matching `Row::relax_refresh` bit for bit:
    /// each lane turns the normal into both root frames as `unrotate` does, and a slot
    /// its row lacks writes nothing.
    #[inline(never)]
    pub(crate) fn refresh(&mut self, aux: &mut PackAux, poses: &[BodyPose]) {
        let n = self.normal;
        let (mut p, mut q, mut qw) = ([W::ZERO; 2], [W::ZERO; 2], [ZERO; 2]);
        for e in 0..2 {
            for k in 0..L {
                let pose = poses[self.ends[e][k] as usize];
                put_w(&mut p[e], k, pose.p);
                let inverse = pose.rot.inverse();
                put_w(&mut q[e], k, V::new(inverse.x, inverse.y, inverse.z));
                qw[e].0[k] = inverse.w;
            }
        }
        let turn = |q: W, w: F| {
            let t = q.cross(n).scale(F::splat(2.0));
            (n + t.scale(w)) + q.cross(t)
        };
        let (low, high) = (turn(q[0], qw[0]), turn(q[1], qw[1]));
        let base = (p[1] - p[0]).dot(n);
        let slop = F(aux.support_slop);
        for s in 0..4 {
            let on = self.has[s];
            if on == ALL_OFF {
                continue;
            }
            let [la, lb] = aux.anchors[s];
            let raw = (base + lb.dot(high)) - la.dot(low);
            let closing: M =
                core::array::from_fn(|k| u32::from(aux.closing_gap[k][s]).wrapping_neg());
            let touching = and(not(closing), and(raw.gt(ZERO), raw.le(slop)));
            self.gap[s] = select(on, select(touching, ZERO, raw), self.gap[s]);
            for k in 0..L {
                if on[k] != 0 {
                    aux.raw_gap[k][s] = raw.0[k];
                }
            }
        }
    }

    /// Capture approach speeds for restitution, skipping a pack whose every
    /// closing speed is provably below `threshold`: where no point has bounced
    /// or closed, such a capture changes no value a later pass reads (D3).
    #[inline(never)]
    pub(crate) fn capture(
        &mut self,
        aux: &mut PackAux,
        vels: &[BodyVel],
        speed_l1: &[(f32, f32)],
        h: f32,
        threshold: f32,
    ) -> bool {
        if !aux.bounced && !aux.has_closing {
            let mut fast = false;
            for k in 0..self.len as usize {
                let (va, wa) = speed_l1[self.ends[0][k] as usize];
                let (vz, wz) = speed_l1[self.ends[1][k] as usize];
                let bound = (va + wa * aux.max_arm[k][0]) + (vz + wz * aux.max_arm[k][1]);
                let n = self.normal.lane(k);
                let long = n.x.abs() > 1. || n.y.abs() > 1. || n.z.abs() > 1.;
                if long || !below(bound, threshold) {
                    fast = true;
                    break;
                }
            }
            if !fast {
                return aux.may_bounce;
            }
        }
        let mut has_closing = false;
        let mut may_bounce = false;
        for k in 0..self.len as usize {
            let count = aux.counts[k] as usize;
            let va = vels[self.ends[0][k] as usize];
            let vz = vels[self.ends[1][k] as usize];
            let n = self.normal.lane(k);
            let swept_rest = self.swept[k] != 0 && aux.restitution[k] > 0.;
            let slop = aux.support_slop[k];
            for s in 0..count {
                let ra = self.slots[s].arms[0].lane(k);
                let rb = self.slots[s].arms[1].lane(k);
                let vn = rel_vel(va.v, va.spin, vz.v, vz.spin, [ra, rb]).dot(n);
                let raw = aux.raw_gap[k][s];
                let mut resp = self.responded[s][k] != 0;
                may_bounce |= capture_point(
                    vn,
                    raw,
                    swept_rest,
                    h,
                    threshold,
                    &mut aux.closing_gap[k][s],
                    &mut aux.approach[k][s],
                    &mut resp,
                );
                if !resp {
                    self.responded[s][k] = 0;
                }
                let cg = aux.closing_gap[k][s];
                has_closing |= cg;
                if cg || aux.has_closing {
                    self.gap[s].0[k] = if !cg && raw > 0. && raw <= slop {
                        0.
                    } else {
                        raw
                    };
                }
            }
        }
        aux.has_closing = has_closing;
        aux.may_bounce = may_bounce;
        may_bounce
    }

    /// Apply restitution for packs that captured an approach past `restitution_threshold`.
    #[cold]
    #[inline(never)]
    pub(crate) fn bounce(
        &mut self,
        aux: &mut PackAux,
        vels: &mut [BodyVel],
        b: &[Body],
        c: PhysicsConfig,
    ) {
        let mut still = false;
        for k in 0..self.len as usize {
            let count = aux.counts[k] as usize;
            let [ia, iz] = [self.ends[0][k] as usize, self.ends[1][k] as usize];
            let (ba, bz) = (&b[ia], &b[iz]);
            let [mut va, mut vz] = [vels[ia], vels[iz]];
            let n = self.normal.lane(k);
            let rest = aux.restitution[k];
            for p in 0..count {
                let s = self.order[k][p] as usize;
                let approach = aux.approach[k][s];
                let kn = self.slots[s].kn.0[k];
                if approach >= -c.restitution_threshold || kn <= 0. {
                    continue;
                }
                if self.responded[s][k] == 0 {
                    still = true;
                    continue;
                }
                let arms = [self.slots[s].arms[0].lane(k), self.slots[s].arms[1].lane(k)];
                if bounce_point(
                    ba,
                    bz,
                    &mut va,
                    &mut vz,
                    arms,
                    n,
                    rest,
                    approach,
                    kn,
                    aux.raw_gap[k][s],
                ) {
                    aux.approach[k][s] = f32::INFINITY;
                    aux.bounced = true;
                } else {
                    still = true;
                }
            }
            (vels[ia], vels[iz]) = (va, vz);
        }
        aux.may_bounce = still;
    }

    /// Whether lane `k`'s row bears load, as `Row::bears_load` reads it.
    pub(crate) fn bears_load(&self, aux: &PackAux, k: usize) -> bool {
        self.swept[k] != 0
            && (0..aux.counts[k] as usize)
                .any(|s| self.j[s].0[k] > 0. && aux.raw_gap[k][s] <= self.depth.0[k])
    }

    /// Write the pack's final impulses back to `rows` once after all substeps.
    pub(crate) fn writeback(&self, aux: &PackAux, rows: &mut [Row]) {
        for k in 0..self.len as usize {
            let r = &mut rows[aux.rows[k] as usize];
            let count = aux.counts[k] as usize;
            for p in 0..count {
                r.t[p] = [self.t[p][0].0[k], self.t[p][1].0[k]];
            }
            for s in 0..count {
                let at = self.slot[k][s] as usize;
                r.j[at] = self.j[s].0[k];
            }
        }
    }

    /// Record keys whose normal impulse is positive this substep (cold watched path).
    #[cold]
    #[inline(never)]
    pub(crate) fn record_pushes(&self, aux: &PackAux, rows: &[Row], pushes: &mut Vec<ManifoldKey>) {
        for k in 0..self.len as usize {
            let count = aux.counts[k] as usize;
            if (0..count).any(|s| self.j[s].0[k] > 0.) {
                pushes.push(rows[aux.rows[k] as usize].key);
            }
        }
    }
}

/// Rare gather when a pack's lanes have differing point permutations.
#[cold]
#[inline(never)]
fn gather_point(pack: &Pack, p: usize) -> (F, F, [W; 2]) {
    let (mut gap, mut support, mut arms) = (ZERO, ZERO, [W::ZERO; 2]);
    for k in 0..L {
        let s = pack.order[k][p].min(3) as usize;
        gap.0[k] = pack.gap[s].0[k];
        support.0[k] = pack.j[s].0[k];
        put_w(&mut arms[0], k, pack.slots[s].arms[0].lane(k));
        put_w(&mut arms[1], k, pack.slots[s].arms[1].lane(k));
    }
    (gap, support, arms)
}

/// Cold friction-disk projection when at least one lane exceeds `mu * j`.
#[cold]
#[inline(never)]
fn disk_clamp(big: M, candidate: [F; 2], squared: F, limit: F) -> [F; 2] {
    let root = each(|k| exact_game_math::sqrt(select(big, squared, ONE).0[k]));
    let scale = limit.div_on(big, root);
    [0, 1].map(|d| select(big, candidate[d] * scale, candidate[d]))
}

/// Rare normal-block clamping, single-point or sequential fallback when not all
/// four lanes take the interior 2x2 block solution.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn normal_fallback(
    block: M,
    both: M,
    on0: M,
    on1: M,
    u0: F,
    v0: F,
    x: F,
    y: F,
    aa: F,
    bb: F,
    cross: F,
    ji: F,
    jj_old: F,
    si: (F, F, F, F),
    sj: (F, F, F, F),
) -> (F, F) {
    let push_out = |(vn, mass, _, bias): (F, F, F, F)| -mass * (vn + bias);
    let single = |q: F, old: F, (_, _, decay, _): (F, F, F, F)| up(old + (q - (decay * old)), ZERO);
    let only0 = and(on0, not(on1));
    let only1 = and(not(on0), on1);
    let a_num = select(block, x, select(only0, push_out(si), x - cross * jj_old));
    let qa = a_num.div_on(on0, aa);
    let xa = up(qa, ZERO);
    let seq_u = select(on0, xa, ji);
    let first = (cross * xa).ge(y);
    let b_num = select(block, y, select(only1, push_out(sj), y - cross * seq_u));
    let qb = b_num.div_on(on1, bb);
    let ya = up(qb, ZERO);
    let seq_v = select(on1, ya, jj_old);
    let block_u = select(both, u0, select(first, xa, ZERO));
    let block_v = select(both, v0, select(first, ZERO, ya));
    (
        select(
            block,
            block_u,
            select(only0, single(qa, ji, si), select(only1, ji, seq_u)),
        ),
        select(
            block,
            block_v,
            select(only0, jj_old, select(only1, single(qb, jj_old, sj), seq_v)),
        ),
    )
}

/// Rare friction fallback when a lane is inactive or its 2x2 tangent block is degenerate.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn friction_fallback(
    on: M,
    regular: M,
    k00: F,
    k01: F,
    k11: F,
    det: F,
    rhs0: F,
    rhs1: F,
) -> (F, F) {
    let pos = |x: F| x.gt(ZERO);
    let first = and(and(on, not(regular)), and(k00.ge(k11), pos(k00)));
    let second = and(and(on, not(regular)), and(not(first), pos(k11)));
    let x_on = or(regular, first);
    let x_num = select(regular, (k11 * rhs0) - (k01 * rhs1), rhs0);
    let x = select(x_on, x_num.div_on(x_on, select(regular, det, k00)), ZERO);
    let y_on = or(regular, second);
    let y_num = select(regular, (k00 * rhs1) - (k01 * rhs0), rhs1);
    let y = select(y_on, y_num.div_on(y_on, select(regular, det, k11)), ZERO);
    let zero = |q: F| select(q.eq(ZERO), ZERO, q);
    (zero(x), zero(y))
}

/// Solve one pack's rows through lanes; return the scalar visits `Row::solve`
/// would count. Both passes select their row equations before entering the point loop.
#[inline(always)]
pub(crate) fn solve(
    pack: &mut Pack,
    vels: &mut [BodyVel],
    c: &PhysicsConfig,
    h: f32,
    relax: bool,
) -> u64 {
    kernel::<false>(pack, vels, (c, h), relax)
}

/// A stage point's normal speed, and its mass scale, impulse scale and bias.
#[inline(always)]
fn speeds(
    ends: &Ends,
    pack: &Pack,
    p: &Held,
    gap: F,
    held: F,
    relax: bool,
    (c, fh): (&PhysicsConfig, F),
) -> (F, F, F, F) {
    let vn = ends.relative(p.arms).dot(pack.normal);
    if relax {
        return (vn, ONE, ZERO, ZERO);
    }
    let open = gap.gt(ZERO);
    let raw = pack.bias_rate * low(gap + pack.depth, ZERO);
    let mut bias = raw.contact_bias(
        F::splat(c.max_push_out_speed),
        held,
        pack.mass_scale,
        pack.impulse_scale,
        vn,
        (F::splat(c.restitution_threshold), pack.swept),
    );
    let mut mass = pack.mass_scale;
    let mut decay = pack.impulse_scale;
    if open != ALL_OFF {
        mass = select(open, ONE, mass);
        decay = select(open, ZERO, decay);
        bias = select(open, gap.div_on(open, fh), bias);
    }
    (vn, mass, decay, bias)
}

/// `SEED` reassociates the normal right side, a difference the comparison with
/// the scalar row must refuse; only the tests instantiate it.
#[inline(never)]
fn kernel<const SEED: bool>(
    pack: &mut Pack,
    vels: &mut [BodyVel],
    (c, h): (&PhysicsConfig, f32),
    relax: bool,
) -> u64 {
    match (
        pack.four_point_pack() && pack.swept == ALL_OFF && pack.rough == ALL_ON,
        relax,
    ) {
        (true, true) => solve_points::<SEED, true, true>(pack, vels, (c, h)),
        (true, false) => solve_points::<SEED, true, false>(pack, vels, (c, h)),
        (false, true) => solve_points::<SEED, false, true>(pack, vels, (c, h)),
        (false, false) => solve_points::<SEED, false, false>(pack, vels, (c, h)),
    }
}

#[inline(never)]
fn solve_points<const SEED: bool, const FULL: bool, const RELAX: bool>(
    pack: &mut Pack,
    vels: &mut [BodyVel],
    (c, h): (&PhysicsConfig, f32),
) -> u64 {
    let relax = RELAX;
    #[cfg(test)]
    {
        pack.whole[2] += u32::from(FULL);
    }
    let mut ends = Ends::load(&pack.ends, vels);
    let len = if FULL { L } else { pack.len as usize };
    let mut visits = 0u64;
    let normal = pack.normal;
    let fh = F::splat(h);

    for stage in 0..2 {
        let (i, jj) = (2 * stage, 2 * stage + 1);
        let (act, same) = if FULL {
            (ALL_ON, ALL_OFF)
        } else {
            (pack.stage[stage], pack.same[stage])
        };
        if act == ALL_OFF {
            continue;
        }
        let cross = select(same, ZERO, pack.coupling[stage]);
        let (pi, pj) = (&pack.slots[i], &pack.slots[jj]);
        let (gi, gj) = (pack.gap[i], pack.gap[jj]);
        let (ji, jj_old) = (pack.j[i], pack.j[jj]);
        let enabled = |p: &Held, gap: F| {
            let free = if relax {
                ALL_OFF
            } else {
                if FULL {
                    ALL_ON
                } else {
                    not(pack.swept)
                }
            };
            let closed = gap.le(ZERO);
            let open_ok: M = core::array::from_fn(|k| closed[k] | free[k]);
            and(p.kn.gt(ZERO), open_ok)
        };
        let on0 = and(act, enabled(pi, gi));
        let second = and(act, not(same));
        let on1 = and(second, enabled(pj, gj));
        let single_i = pi.kn * ji;
        let single_j = pj.kn * jj_old;
        let seed_i = select(on1, single_i + cross * jj_old, single_i);
        let seed_j = select(on0, single_j + cross * ji, single_j);
        let si = speeds(&ends, pack, pi, gi, seed_i, relax, (c, fh));
        let sj = speeds(&ends, pack, pj, gj, seed_j, relax, (c, fh));
        let rhs = |seed: F, (vn, mass, decay, bias): (F, F, F, F)| {
            if SEED {
                return seed - (mass * (vn + bias) + decay * seed);
            }
            seed - mass * (vn + bias) - decay * seed
        };
        let x = rhs(seed_i, si);
        let y = rhs(seed_j, sj);
        let (aa, bb) = (pi.kn, pj.kn);
        let det = aa * bb - cross * cross;
        for k in 0..len {
            visits += u64::from(on0[k] & 1) + u64::from(on1[k] & 1);
        }
        let block = and(and(on0, on1), det.gt(F::splat(1e-6) * aa * bb));
        let u0 = (bb * x - cross * y).div_on(block, det);
        let v0 = (aa * y - cross * x).div_on(block, det);
        let both = and(u0.ge(ZERO), v0.ge(ZERO));

        let (u, v) = if and(block, both) == ALL_ON {
            (u0, v0)
        } else {
            normal_fallback(
                block, both, on0, on1, u0, v0, x, y, aa, bb, cross, ji, jj_old, si, sj,
            )
        };
        let du = u - ji;
        let dv = select(same, ZERO, v - jj_old);
        pack.j[i] = select(act, u, ji);
        pack.j[jj] = select(second, v, jj_old);
        pack.responded[i] =
            core::array::from_fn(|k| pack.responded[i][k] | (act[k] & du.gt(ZERO)[k]));
        pack.responded[jj] =
            core::array::from_fn(|k| pack.responded[jj][k] | (second[k] & dv.gt(ZERO)[k]));
        let w = [
            pi.wn[0].scale(du) + pj.wn[0].scale(dv),
            pi.wn[1].scale(du) + pj.wn[1].scale(dv),
        ];
        ends.push(pack.inverse, act, normal.scale(du + dv), w);
    }

    let [t, u] = pack.basis;
    let uniform = FULL || pack.uniform_order;
    for p in 0..4 {
        let (gap, support, arms) = if uniform {
            let s = pack.common_order[p] as usize;
            (pack.gap[s], pack.j[s], pack.slots[s].arms)
        } else {
            gather_point(pack, p)
        };
        let rough = if FULL {
            ALL_ON
        } else {
            and(pack.has[p], pack.rough)
        };
        let act = and(rough, not(gap.gt(ZERO)));
        if act == ALL_OFF {
            continue;
        }
        for k in 0..len {
            visits += 2 * u64::from(act[k] & 1);
        }
        let f = &pack.points[p];
        let [xx, xy, yy] = f.kt;
        let v = ends.relative(arms);
        let (rhs0, rhs1) = (-v.dot(t), -v.dot(u));
        let product = xx * yy;
        let det = product - (xy * xy);
        let regular = and(
            act,
            and(
                and(xx.gt(ZERO), yy.gt(ZERO)),
                det.gt(F::splat(1e-6) * product),
            ),
        );
        let (x, y) = if regular == ALL_ON {
            let zero = |q: F| select(q.eq(ZERO), ZERO, q);
            (
                zero(((yy * rhs0) - (xy * rhs1)) / det),
                zero(((xx * rhs1) - (xy * rhs0)) / det),
            )
        } else {
            friction_fallback(act, regular, xx, xy, yy, det, rhs0, rhs1)
        };
        let old = pack.t[p];
        let mut candidate = [old[0] + x, old[1] + y];
        let degenerate = det.le(F::splat(1e-6) * xx * yy);
        if degenerate != ALL_OFF {
            let wide = xx.ge(yy);
            candidate[1] = select(and(degenerate, wide), ZERO, candidate[1]);
            candidate[0] = select(and(degenerate, not(wide)), ZERO, candidate[0]);
        }
        let limit = pack.mu * support;
        let squared = candidate[0] * candidate[0] + candidate[1] * candidate[1];
        let big = and(act, squared.gt(limit * limit));
        if big != ALL_OFF {
            candidate = disk_clamp(big, candidate, squared, limit);
        }
        let next = [0, 1].map(|d| select(act, candidate[d], old[d]));
        let (dt, du) = (next[0] - old[0], next[1] - old[1]);
        pack.t[p] = next;
        let w = [
            f.wt[0][0].scale(dt) + f.wt[1][0].scale(du),
            f.wt[0][1].scale(dt) + f.wt[1][1].scale(du),
        ];
        ends.push(pack.inverse, act, t.scale(dt) + u.scale(du), w);
    }
    ends.store(&pack.ends, len, vels);
    visits
}

#[cfg(test)]
#[path = "../../tests/unit/lanes.rs"]
mod tests;

/// The scalar reference of a batched step and its comparison with every pack
/// operation (LLP 1188 D3).
#[cfg(any(test, physics_lanes_check))]
#[cfg_attr(not(physics_lanes_check), allow(dead_code))]
pub(crate) mod check {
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
    fn lane(
        pack: &Pack,
        aux: &PackAux,
        k: usize,
        row: &Row,
    ) -> (Row, RowPoints, [f32; 4], [f32; 2]) {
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
        rp.support_slop = aux.support_slop[k];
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
            point.gap = aux.raw_gap[k][s];
            point.closing_gap = aux.closing_gap[k][s];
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
                Op::Refresh => flip(&mut aux.raw_gap[k][0]),
                Op::Capture => aux.closing_gap[k][0] = !aux.closing_gap[k][0],
                Op::Warm => flip(&mut pack.t[0][0].0[k]),
                Op::Velocity | Op::RelaxFirst | Op::Relax => flip(&mut pack.j[0].0[k]),
                Op::Bounce => flip(&mut vels[pack.ends[1][k] as usize].v.x),
            }
        }
    }
}
