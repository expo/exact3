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
const TWO: F = F::splat(2.0);
const EPS_1E6: F = F::splat(1e-6);
const EPS_F32: F = F::splat(f32::EPSILON);

#[inline(always)]
fn max_end(ends: &[[u32; L]; 2]) -> usize {
    let a = ends[0][0].max(ends[0][1]).max(ends[0][2]).max(ends[0][3]);
    let b = ends[1][0].max(ends[1][1]).max(ends[1][2]).max(ends[1][3]);
    a.max(b) as usize
}

#[inline(always)]
fn turn_normal(n: W, q: W, w: F) -> W {
    let t = q.cross(n).scale(TWO);
    (n + t.scale(w)) + q.cross(t)
}

impl W {
    #[inline(always)]
    fn gather(f: impl Fn(usize) -> V) -> W {
        let v = [f(0), f(1), f(2), f(3)];
        W {
            x: F([v[0].x, v[1].x, v[2].x, v[3].x]),
            y: F([v[0].y, v[1].y, v[2].y, v[3].y]),
            z: F([v[0].z, v[1].z, v[2].z, v[3].z]),
        }
    }

    #[cfg_attr(target_arch = "wasm32", inline)]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn rotate(self, q: W, w: F) -> W {
        let t = q.cross(self).scale(TWO);
        self + t.scale(w) + q.cross(t)
    }

    #[cfg_attr(target_arch = "wasm32", inline)]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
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
    [v.lane(0), v.lane(1), v.lane(2), v.lane(3)]
}

/// The two bodies of each lane.
struct Ends {
    v: [W; 2],
    spin: [W; 2],
}
impl Ends {
    #[cfg_attr(target_arch = "wasm32", inline)]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn load(ends: [[u32; L]; 2], vels: &[BodyVel]) -> Self {
        let a = ends[0].map(|i| i as usize);
        let b = ends[1].map(|i| i as usize);
        let bound = a[0]
            .max(a[1])
            .max(a[2])
            .max(a[3])
            .max(b[0].max(b[1]).max(b[2]).max(b[3]));
        let vels = &vels[..=bound];
        let mut out = Self {
            v: [W::ZERO; 2],
            spin: [W::ZERO; 2],
        };
        for (e, ids) in [a, b].into_iter().enumerate() {
            for (k, id) in ids.into_iter().enumerate() {
                let body = vels[id];
                put_w(&mut out.v[e], k, body.v);
                put_w(&mut out.spin[e], k, body.spin);
            }
        }
        out
    }
    #[cfg_attr(target_arch = "wasm32", inline)]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn store(&self, ends: [[u32; L]; 2], len: usize, vels: &mut [BodyVel]) {
        let a = ends[0].map(|i| i as usize);
        let b = ends[1].map(|i| i as usize);
        let bound = a[0]
            .max(a[1])
            .max(a[2])
            .max(a[3])
            .max(b[0].max(b[1]).max(b[2]).max(b[3]));
        let vels = &mut vels[..=bound];
        let len = len.min(L);
        for k in 0..len {
            for (e, ids) in [a, b].into_iter().enumerate() {
                let body = &mut vels[ids[k]];
                body.v = self.v[e].lane(k);
                body.spin = self.spin[e].lane(k);
            }
        }
    }
    #[inline(always)]
    fn relative(&self, [ra, rb]: [W; 2]) -> W {
        let hi = self.v[1] + self.spin[1].cross(rb);
        let lo = self.v[0] + self.spin[0].cross(ra);
        hi - lo
    }
    /// `push` in lanes: only the lanes `on` change.
    #[cfg_attr(target_arch = "wasm32", inline)]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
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
    /// Each slot's anchors in its two root frames, in lanes.
    anchors: [[W; 2]; 4],
    raw_gap: [F; 4],
    support_slop: F,
    closing_gap: [M; 4],
    pub(crate) rows: [u32; L],
    restitution: [f32; L],
    approach: [[f32; 4]; L],
    max_arm: [[f32; 2]; L],
    counts: [u8; L],
    has_support_slop: bool,
    bounced: bool,
    has_closing: bool,
    pub(crate) may_bounce: bool,
}

/// The hot terms and live impulses of up to `L` contact rows of one batch, in
/// lanes. A lane with no row repeats the first row's indices and is never active.
/// Normal/relaxation state precedes friction tables so relaxation passes stay dense.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pack {
    slots: [Held; 4],
    /// Live solver state owned by the pack across substeps: impulses and support gaps.
    pub(crate) j: [F; 4],
    gap: [F; 4],
    normal: W,
    inverse: [F; 2],
    mass_scale: F,
    impulse_scale: F,
    bias_rate: F,
    depth: F,
    coupling: [F; 2],
    t: [[F; 2]; 4],
    basis: [W; 2],
    mu: F,
    ends: [[u32; L]; 2],
    /// Lanes with a pair stage, lanes whose stage has one point, lanes with a point.
    stage: [M; 2],
    same: [M; 2],
    has: [M; 4],
    rough: M,
    swept: M,
    responded: [M; 4],
    /// Slot `s` of lane `k` holds natural point `slot[k][s]`, `order[min(s, count - 1)]`.
    slot: [[u8; 4]; L],
    /// Natural point `p` of lane `k` sits in slot `order[k][p]` (for `p < count`).
    order: [[u8; 4]; L],
    /// Shared involution permutation (`o[o[p]] == p`) when `uniform_order` holds; maps both slot->point and point->slot.
    common_order: [u8; 4],
    pub(crate) len: u8,
    uniform_order: bool,
    points: [Friction; 4],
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
        orders: &[[u8; 4]],
        b: &[Body],
    ) {
        let len = group.len();
        debug_assert!(len <= L && group.iter().all(|&i| rows[i].joint.is_none()));
        self.len = len as u8;
        aux.bounced = false;
        aux.has_closing = false;
        aux.may_bounce = false;
        aux.has_support_slop = false;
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
            let ord = orders[src];
            let count = if real { row.count } else { 0 };
            aux.rows[k] = index as u32;
            aux.counts[k] = count as u8;
            for e in 0..2 {
                self.ends[e][k] = row.ids[e] as u32;
                self.inverse[e].0[k] = b[row.ids[e]].mass.inv_mass;
            }
            let last = row.count.max(1) - 1;
            for s in 0..4 {
                let pi = ord[s.min(last)] as usize;
                self.slot[k][s] = pi as u8;
                self.order[k][s] = ord[s];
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
        // `Row::order` applies at most one transposition (`swap(1, opposite)`), so every
        // permutation is an involution (`o[o[p]] == p`) usable in both directions.
        debug_assert!((0..len).all(|k| {
            let o = self.order[k];
            (0..4).all(|p| o[(o[p] as usize) & 3] == p as u8)
        }));
    }

    /// Prepare a full pack with a shared point permutation directly in solve order.
    /// Mass terms and rotations follow the scalar row, including its dot-product rounding.
    pub(super) fn prepare_four(
        &mut self,
        aux: &mut PackAux,
        rows: &[Row],
        g: &[usize],
        orders: &[[u8; 4]],
        bodies: &[Body],
        slop: f32,
    ) -> bool {
        if g.len() != L
            || !g
                .iter()
                .enumerate()
                .all(|(k, &i)| rows[i].count == 4 && orders[k] == orders[0])
        {
            return false;
        }
        self.headers(aux, rows, g, orders, bodies);
        let row: [&Row; L] = [&rows[g[0]], &rows[g[1]], &rows[g[2]], &rows[g[3]]];
        let ends = [0, 1].map(|e| row.map(|r| &bodies[r.ids[e]]));
        let pos = ends.map(|b| W::gather(|k| b[k].p));
        let rot = ends.map(|b| {
            W::gather(|k| {
                let q = b[k].rot;
                V::new(q.x, q.y, q.z)
            })
        });
        let w = ends.map(|b| F(b.map(|b| b.rot.w)));
        let inertia = [
            [
                F(ends[0].map(|b| b.inertia[0])),
                F(ends[0].map(|b| b.inertia[1])),
                F(ends[0].map(|b| b.inertia[2])),
                F(ends[0].map(|b| b.inertia[3])),
                F(ends[0].map(|b| b.inertia[4])),
                F(ends[0].map(|b| b.inertia[5])),
            ],
            [
                F(ends[1].map(|b| b.inertia[0])),
                F(ends[1].map(|b| b.inertia[1])),
                F(ends[1].map(|b| b.inertia[2])),
                F(ends[1].map(|b| b.inertia[3])),
                F(ends[1].map(|b| b.inertia[4])),
                F(ends[1].map(|b| b.inertia[5])),
            ],
        ];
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
            let pi = usize::from(pi) & 3;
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
            select(thin, EPS_F32, ZERO),
        );
        aux.support_slop = support;
        aux.has_support_slop = support.gt(ZERO) != ALL_OFF;
        for (s, raw) in raw.into_iter().enumerate() {
            self.gap[s] = select(and(raw.gt(ZERO), raw.le(support)), ZERO, raw);
            aux.raw_gap[s] = raw;
        }
        aux.max_arm = [
            [max_arm[0].0[0], max_arm[1].0[0]],
            [max_arm[0].0[1], max_arm[1].0[1]],
            [max_arm[0].0[2], max_arm[1].0[2]],
            [max_arm[0].0[3], max_arm[1].0[3]],
        ];
        self.responded = [ALL_OFF; 4];
        aux.closing_gap = [ALL_OFF; 4];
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
        let last_src = group.len() - 1;
        let orders = std::array::from_fn::<_, L, _>(|k| rps[k.min(last_src)].order);
        self.headers(aux, rows, group, &orders, b);
        let on = |c: bool| u32::from(c).wrapping_neg();
        for k in 0..L {
            let src = if k < group.len() { k } else { 0 };
            let (row, rp) = (&rows[group[src]], &rps[src]);
            let sl = self.slot[k].map(usize::from);
            for s in 0..2 {
                self.coupling[s].0[k] = rp.coupling[s];
            }
            aux.support_slop.0[k] = rp.support_slop;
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
                aux.raw_gap[s].0[k] = p.gap;
                self.gap[s].0[k] = Row::support_gap(rp, pi);
                self.responded[s][k] = on(p.responded);
                aux.approach[k][s] = p.approach;
                aux.closing_gap[s][k] = on(p.closing_gap);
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
        aux.has_support_slop = aux.support_slop.gt(ZERO) != ALL_OFF;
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

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    fn four_point_pack(&self) -> bool {
        self.has[3] == ALL_ON && self.uniform_order
    }

    #[cfg_attr(target_arch = "wasm32", inline)]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn warm_slot<const FULL: bool>(&mut self, s: usize, active: M) -> (W, [W; 2]) {
        let open = and(active, self.gap[s].gt(ZERO));
        if open != ALL_OFF && self.swept != ALL_OFF {
            self.j[s] = select(and(open, self.swept), ZERO, self.j[s]);
        }
        let (jt, ju, wt0, wt1) = if FULL || self.uniform_order {
            // `common_order` is an involution (`o[o[p]] == p`), mapping slot `s` -> natural point `pt`.
            let pt = (self.common_order[s] as usize) & 3;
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
        #[cfg(target_arch = "wasm32")]
        self.warm_points::<false>(vels);
        #[cfg(not(target_arch = "wasm32"))]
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
        let mut ends = Ends::load(self.ends, vels);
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
        ends.store(self.ends, if FULL { L } else { self.len as usize }, vels);
    }

    /// Refresh contact gaps from compact `poses`, matching `Row::relax_refresh` bit for bit:
    /// each lane turns the normal into both root frames as `unrotate` does, and a slot
    /// its row lacks writes nothing.
    #[inline(never)]
    pub(crate) fn refresh(&mut self, aux: &mut PackAux, poses: &[BodyPose]) {
        let ends = self.ends;
        let poses = &poses[..=max_end(&ends)];
        let n = self.normal;
        let (mut p, mut q, mut qw) = ([W::ZERO; 2], [W::ZERO; 2], [ZERO; 2]);
        for e in 0..2 {
            for k in 0..L {
                let pose = poses[ends[e][k] as usize];
                put_w(&mut p[e], k, pose.p);
                let inverse = pose.rot.inverse();
                put_w(&mut q[e], k, V::new(inverse.x, inverse.y, inverse.z));
                qw[e].0[k] = inverse.w;
            }
        }
        let low = turn_normal(n, q[0], qw[0]);
        let high = turn_normal(n, q[1], qw[1]);
        let base = (p[1] - p[0]).dot(n);
        let full = self.has[3] == ALL_ON;
        let sloppy = aux.has_support_slop;
        let slop = aux.support_slop;
        for s in 0..4 {
            let on = if full { ALL_ON } else { self.has[s] };
            if !full && on == ALL_OFF {
                continue;
            }
            let [la, lb] = aux.anchors[s];
            let raw = (base + lb.dot(high)) - la.dot(low);
            let gap = if sloppy {
                let touching = and(not(aux.closing_gap[s]), and(raw.gt(ZERO), raw.le(slop)));
                select(touching, ZERO, raw)
            } else {
                raw
            };
            if full {
                self.gap[s] = gap;
                aux.raw_gap[s] = raw;
            } else {
                self.gap[s] = select(on, gap, self.gap[s]);
                aux.raw_gap[s] = select(on, raw, aux.raw_gap[s]);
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
            let slop = aux.support_slop.0[k];
            for s in 0..count {
                let ra = self.slots[s].arms[0].lane(k);
                let rb = self.slots[s].arms[1].lane(k);
                let vn = rel_vel(va.v, va.spin, vz.v, vz.spin, [ra, rb]).dot(n);
                let raw = aux.raw_gap[s].0[k];
                let mut resp = self.responded[s][k] != 0;
                let mut cg = aux.closing_gap[s][k] != 0;
                may_bounce |= capture_point(
                    vn,
                    raw,
                    swept_rest,
                    h,
                    threshold,
                    &mut cg,
                    &mut aux.approach[k][s],
                    &mut resp,
                );
                aux.closing_gap[s][k] = u32::from(cg).wrapping_neg();
                if !resp {
                    self.responded[s][k] = 0;
                }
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
                    aux.raw_gap[s].0[k],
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
                .any(|s| self.j[s].0[k] > 0. && aux.raw_gap[s].0[k] <= self.depth.0[k])
    }

    /// Write the pack's final impulses back to `rows` once after all substeps.
    pub(crate) fn writeback(&self, aux: &PackAux, rows: &mut [Row]) {
        let len = (self.len as usize).min(L);
        for k in 0..len {
            let r = &mut rows[aux.rows[k] as usize];
            let count = (aux.counts[k] as usize).min(4);
            for p in 0..count {
                r.t[p] = [self.t[p][0].0[k], self.t[p][1].0[k]];
            }
            for s in 0..count {
                let at = (self.slot[k][s] as usize) & 3;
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

/// Friction-disk projection when at least one lane exceeds `mu * j`.
#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn disk_clamp(big: M, candidate: [F; 2], squared: F, limit: F) -> [F; 2] {
    let s = select(big, squared, ONE);
    let root = F([
        exact_game_math::sqrt(s.0[0]),
        exact_game_math::sqrt(s.0[1]),
        exact_game_math::sqrt(s.0[2]),
        exact_game_math::sqrt(s.0[3]),
    ]);
    let scale = limit.div_on(big, root);
    [
        select(big, candidate[0] * scale, candidate[0]),
        select(big, candidate[1] * scale, candidate[1]),
    ]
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
#[cfg_attr(target_arch = "wasm32", inline)]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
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
#[cfg_attr(target_arch = "wasm32", inline)]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn speeds(
    ends: &Ends,
    pack: &Pack,
    p: &Held,
    gap: F,
    held: F,
    relax: bool,
    (max_push, rest_thresh, fh): (F, F, F),
) -> (F, F, F, F) {
    let vn = ends.relative(p.arms).dot(pack.normal);
    if relax {
        return (vn, ONE, ZERO, ZERO);
    }
    let open = gap.gt(ZERO);
    let raw = pack.bias_rate * low(gap + pack.depth, ZERO);
    let mut bias = raw.contact_bias(
        max_push,
        held,
        pack.mass_scale,
        pack.impulse_scale,
        vn,
        (rest_thresh, pack.swept),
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
    #[cfg(target_arch = "wasm32")]
    {
        solve_points::<SEED, false, false>(pack, vels, (c, h), relax)
    }
    #[cfg(not(target_arch = "wasm32"))]
    match (
        pack.four_point_pack() && pack.swept == ALL_OFF && pack.rough == ALL_ON,
        relax,
    ) {
        (true, true) => solve_points::<SEED, true, true>(pack, vels, (c, h), true),
        (true, false) => solve_points::<SEED, true, false>(pack, vels, (c, h), false),
        (false, true) => solve_points::<SEED, false, true>(pack, vels, (c, h), true),
        (false, false) => solve_points::<SEED, false, false>(pack, vels, (c, h), false),
    }
}

#[inline(never)]
fn solve_points<const SEED: bool, const FULL: bool, const RELAX: bool>(
    pack: &mut Pack,
    vels: &mut [BodyVel],
    (c, h): (&PhysicsConfig, f32),
    relax_arg: bool,
) -> u64 {
    let relax = if cfg!(target_arch = "wasm32") {
        relax_arg
    } else {
        RELAX
    };
    #[cfg(test)]
    {
        pack.whole[2] += u32::from(FULL);
    }
    let end_ids = pack.ends;
    let mut ends = Ends::load(end_ids, vels);
    let len = if FULL { L } else { pack.len as usize };
    let mut norm_act = [ALL_OFF; 4];
    let mut fric_act = [ALL_OFF; 4];
    let fh = F::splat(h);
    let max_push = F::splat(c.max_push_out_speed);
    let rest_thresh = F::splat(c.restitution_threshold);

    {
        let normal = pack.normal;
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
                } else if FULL {
                    ALL_ON
                } else {
                    not(pack.swept)
                };
                and(p.kn.gt(ZERO), or(gap.le(ZERO), free))
            };
            let on0 = and(act, enabled(pi, gi));
            let second = and(act, not(same));
            let on1 = and(second, enabled(pj, gj));
            norm_act[i] = on0;
            norm_act[jj] = on1;
            let single_i = pi.kn * ji;
            let single_j = pj.kn * jj_old;
            let seed_i = select(on1, single_i + cross * jj_old, single_i);
            let seed_j = select(on0, single_j + cross * ji, single_j);
            let si = speeds(
                &ends,
                pack,
                pi,
                gi,
                seed_i,
                relax,
                (max_push, rest_thresh, fh),
            );
            let sj = speeds(
                &ends,
                pack,
                pj,
                gj,
                seed_j,
                relax,
                (max_push, rest_thresh, fh),
            );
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
            let block = and(and(on0, on1), det.gt(EPS_1E6 * aa * bb));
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
            pack.responded[i] = or(pack.responded[i], and(act, du.gt(ZERO)));
            pack.responded[jj] = or(pack.responded[jj], and(second, dv.gt(ZERO)));
            let p = normal.scale(du + dv);
            let w0 = pi.wn[0].scale(du) + pj.wn[0].scale(dv);
            ends.v[0] = W::select(act, ends.v[0] - p.scale(pack.inverse[0]), ends.v[0]);
            ends.spin[0] = W::select(act, ends.spin[0] - w0, ends.spin[0]);
            let w1 = pi.wn[1].scale(du) + pj.wn[1].scale(dv);
            ends.v[1] = W::select(act, ends.v[1] + p.scale(pack.inverse[1]), ends.v[1]);
            ends.spin[1] = W::select(act, ends.spin[1] + w1, ends.spin[1]);
        }
    }

    let [t, u] = pack.basis;
    let mu = pack.mu;
    let uniform = FULL || pack.uniform_order;
    for p in 0..4 {
        let (gap, support, arms) = if uniform {
            // `common_order` is an involution (`o[o[p]] == p`), mapping natural point `p` -> slot `s`.
            let s = (pack.common_order[p] as usize) & 3;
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
        fric_act[p] = act;
        let f = &pack.points[p];
        let [xx, xy, yy] = f.kt;
        let v = ends.relative(arms);
        let (rhs0, rhs1) = (-v.dot(t), -v.dot(u));
        let product = xx * yy;
        let det = product - (xy * xy);
        let regular = and(
            act,
            and(and(xx.gt(ZERO), yy.gt(ZERO)), det.gt(EPS_1E6 * product)),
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
        let degenerate = det.le(EPS_1E6 * xx * yy);
        if degenerate != ALL_OFF {
            let wide = xx.ge(yy);
            candidate[1] = select(and(degenerate, wide), ZERO, candidate[1]);
            candidate[0] = select(and(degenerate, not(wide)), ZERO, candidate[0]);
        }
        let limit = mu * support;
        let squared = candidate[0] * candidate[0] + candidate[1] * candidate[1];
        let big = and(act, squared.gt(limit * limit));
        if big != ALL_OFF {
            candidate = disk_clamp(big, candidate, squared, limit);
        }
        let next = [
            select(act, candidate[0], old[0]),
            select(act, candidate[1], old[1]),
        ];
        let (dt, du) = (next[0] - old[0], next[1] - old[1]);
        pack.t[p] = next;
        let dp = t.scale(dt) + u.scale(du);
        let w0 = f.wt[0][0].scale(dt) + f.wt[1][0].scale(du);
        ends.v[0] = W::select(act, ends.v[0] - dp.scale(pack.inverse[0]), ends.v[0]);
        ends.spin[0] = W::select(act, ends.spin[0] - w0, ends.spin[0]);
        let w1 = f.wt[0][1].scale(dt) + f.wt[1][1].scale(du);
        ends.v[1] = W::select(act, ends.v[1] + dp.scale(pack.inverse[1]), ends.v[1]);
        ends.spin[1] = W::select(act, ends.spin[1] + w1, ends.spin[1]);
    }
    ends.store(end_ids, len, vels);
    let mut visits = 0u64;
    for k in 0..len {
        let n = (norm_act[0][k] & 1)
            + (norm_act[1][k] & 1)
            + (norm_act[2][k] & 1)
            + (norm_act[3][k] & 1);
        let f = (fric_act[0][k] & 1)
            + (fric_act[1][k] & 1)
            + (fric_act[2][k] & 1)
            + (fric_act[3][k] & 1);
        visits += u64::from(n + 2 * f);
    }
    visits
}

#[cfg(test)]
#[path = "../../tests/unit/lanes.rs"]
mod tests;

#[cfg(any(test, physics_lanes_check))]
#[cfg_attr(not(physics_lanes_check), allow(dead_code))]
#[path = "lanes_check.rs"]
pub(crate) mod check;
