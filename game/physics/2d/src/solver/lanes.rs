//! Planar four-lane solver passes (LLP 1188 D3): each pack owns its impulses,
//! gaps and effective masses in lanes, reading and writing compact velocity and
//! pose arrays so substeps touch no `Row` or `Body` table.
// Lanes index several parallel arrays by one lane or slot index, and a negated
// comparison keeps a NaN on the conservative side.
#![allow(clippy::needless_range_loop, clippy::neg_cmp_op_on_partial_ord)]
use super::*;
pub(crate) use exact_game_physics_core::lanes::L;
use exact_game_physics_core::lanes::*;

const ALL_ON: M = [!0; L];
const ALL_OFF: M = [0; L];
const EPS_1E6: F = F::splat(1e-6);
const EPS_F32: F = F::splat(f32::EPSILON);
const ACTIVE: [M; L + 1] = [
    ALL_OFF,
    [!0, 0, 0, 0],
    [!0, !0, 0, 0],
    [!0, !0, !0, 0],
    ALL_ON,
];

#[inline(always)]
fn max_end(ends: &[[u32; L]; 2]) -> usize {
    let a = ends[0][0].max(ends[0][1]).max(ends[0][2]).max(ends[0][3]);
    let b = ends[1][0].max(ends[1][1]).max(ends[1][2]).max(ends[1][3]);
    a.max(b) as usize
}

#[derive(Clone, Copy, Default)]
pub(crate) struct BodyVel {
    pub v: V,
    pub spin: f32,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct BodyPose {
    pub p: V,
    pub rot: V,
}

#[inline(always)]
fn abs_f(x: F) -> F {
    F([x.0[0].abs(), x.0[1].abs(), x.0[2].abs(), x.0[3].abs()])
}

#[inline(always)]
fn clamp_lane(x: F, lo: F, hi: F) -> F {
    let v = select(x.lt(lo), lo, select(x.gt(hi), hi, x));
    select(v.eq(ZERO), ZERO, v)
}

/// The two bodies' velocities for each lane of a pack.
struct Ends {
    vx: [F; 2],
    vy: [F; 2],
    spin: [F; 2],
}
impl Ends {
    #[cfg_attr(target_arch = "wasm32", inline)]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn load(ends: &[[u32; L]; 2], vels: &[BodyVel]) -> Self {
        let vels = &vels[..=max_end(ends)];
        let mut out = Self {
            vx: [ZERO; 2],
            vy: [ZERO; 2],
            spin: [ZERO; 2],
        };
        for e in 0..2 {
            for k in 0..L {
                let b = vels[ends[e][k] as usize];
                out.vx[e].0[k] = b.v.x;
                out.vy[e].0[k] = b.v.y;
                out.spin[e].0[k] = b.spin;
            }
        }
        out
    }

    #[cfg_attr(target_arch = "wasm32", inline)]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn store(&self, ends: &[[u32; L]; 2], len: usize, vels: &mut [BodyVel]) {
        let vels = &mut vels[..=max_end(ends)];
        let len = len.min(L);
        for k in 0..len {
            for e in 0..2 {
                let b = &mut vels[ends[e][k] as usize];
                b.v = V::new(self.vx[e].0[k], self.vy[e].0[k]);
                b.spin = self.spin[e].0[k];
            }
        }
    }

    /// Apply `(dj, dt)` impulses in lanes, matching `Row::apply` bit for bit.
    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(target_arch = "wasm32", inline)]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn apply(&mut self, pack: &Pack, on: M, dj: [F; 2], dt: [F; 2]) {
        let j_sum = dj[0] + dj[1];
        let t_sum = dt[0] + dt[1];
        let px = pack.nx * j_sum + pack.tx * t_sum;
        let py = pack.ny * j_sum + pack.ty * t_sum;
        let im0 = -pack.inv_mass[0];
        let im1 = pack.inv_mass[1];
        let ii0 = -pack.inv_inertia[0];
        let ii1 = pack.inv_inertia[1];
        let torq0 = (pack.n_arm[0][0] * dj[0] + pack.n_arm[0][1] * dj[1])
            + (pack.t_arm[0][0] * dt[0] + pack.t_arm[0][1] * dt[1]);
        let torq1 = (pack.n_arm[1][0] * dj[0] + pack.n_arm[1][1] * dj[1])
            + (pack.t_arm[1][0] * dt[0] + pack.t_arm[1][1] * dt[1]);
        self.vx[0] = select(on, self.vx[0] + px * im0, self.vx[0]);
        self.vy[0] = select(on, self.vy[0] + py * im0, self.vy[0]);
        self.spin[0] = select(on, self.spin[0] + ii0 * torq0, self.spin[0]);
        self.vx[1] = select(on, self.vx[1] + px * im1, self.vx[1]);
        self.vy[1] = select(on, self.vy[1] + py * im1, self.vy[1]);
        self.spin[1] = select(on, self.spin[1] + ii1 * torq1, self.spin[1]);
    }
}

/// Cold per-pack data touched only by refresh, restitution, and writeback.
#[derive(Clone, Copy, Default)]
pub(crate) struct PackAux {
    anchors: [[[F; 2]; 2]; 2],
    disc_radius: [F; 2],
    geom_gap: [F; 2],
    max_arm: [F; 2],
    touching: M,
    thin: M,
    pub(crate) rows: [u32; L],
    restitution: [f32; L],
    approach: [[f32; 2]; L],
    pub(crate) counts: [u8; L],
    closing_gap: [[bool; 2]; L],
    bounced: bool,
    has_closing: bool,
    pub(crate) may_bounce: bool,
    /// This step's lane refreshes, and those with a rounded lane, a resting swept
    /// lane's band and a thin lane's band.
    #[cfg(test)]
    pub(crate) reached: [u32; 4],
}

/// Hot SoA pack of two to `L` planar contact rows.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pack {
    inv_mass: [F; 2],
    inv_inertia: [F; 2],
    nx: F,
    ny: F,
    tx: F,
    ty: F,
    mu: F,
    depth: F,
    mass_scale: F,
    impulse_scale: F,
    bias_rate: F,
    n_arm: [[F; 2]; 2],
    n_diag: [F; 2],
    n_off: F,
    t_arm: [[F; 2]; 2],
    t_diag: [F; 2],
    t_off: F,
    gap: [F; 2],
    pub(crate) j: [F; 2],
    t: [F; 2],
    swept: M,
    two: M,
    responded: [M; 2],
    ends: [[u32; L]; 2],
    len: u8,
}

impl Pack {
    #[inline(always)]
    fn active(&self) -> M {
        ACTIVE[(self.len as usize).min(L)]
    }
    /// Populate `self` and `aux` from `group`, and run initial pose refresh.
    #[inline(never)]
    pub(crate) fn fill(
        &mut self,
        aux: &mut PackAux,
        rows: &[Row],
        group: &[usize],
        b: &[Body],
        poses: &[BodyPose],
        slop: f32,
    ) {
        let len = group.len();
        debug_assert!(len <= L && group.iter().all(|&i| rows[i].joint.is_none()));
        self.len = len as u8;
        aux.bounced = false;
        aux.has_closing = false;
        aux.may_bounce = false;
        let on = |c: bool| u32::from(c).wrapping_neg();
        for k in 0..L {
            let real = k < len;
            let index = group[if real { k } else { 0 }];
            let row = &rows[index];
            let count = if real { row.count } else { 0 };
            aux.rows[k] = index as u32;
            aux.counts[k] = count as u8;
            for e in 0..2 {
                let id = row.ids[e];
                self.ends[e][k] = id as u32;
                self.inv_mass[e].0[k] = b[id].mass.inv_mass;
                self.inv_inertia[e].0[k] = b[id].mass.inv_inertia;
                for p in 0..2 {
                    let a = row.anchors[e][p];
                    aux.anchors[e][p][0].0[k] = a.x;
                    aux.anchors[e][p][1].0[k] = a.y;
                }
            }
            for e in 0..2 {
                aux.disc_radius[e].0[k] = row.disc_radius[e];
            }
            aux.touching[k] = 0;
            aux.thin[k] = on(row.depth > 0. && row.depth < slop);
            aux.restitution[k] = row.restitution;
            aux.closing_gap[k] = [false; 2];
            aux.approach[k] = [0.; 2];
            self.nx.0[k] = row.n.x;
            self.ny.0[k] = row.n.y;
            let t = tangent_2d(row.n);
            self.tx.0[k] = t.x;
            self.ty.0[k] = t.y;
            self.mu.0[k] = row.mu;
            self.depth.0[k] = row.depth;
            let soft = row.coeff.unwrap_or(SoftCoeffs::HARD);
            self.mass_scale.0[k] = soft.mass_scale;
            self.impulse_scale.0[k] = soft.impulse_scale;
            self.bias_rate.0[k] = soft.bias_rate;
            self.swept[k] = on(row.swept);
            self.two[k] = on(count == 2);
            self.j[0].0[k] = row.j.x;
            self.j[1].0[k] = row.j.y;
            self.t[0].0[k] = row.t.x;
            self.t[1].0[k] = row.t.y;
            self.responded[0][k] = 0;
            self.responded[1][k] = 0;
        }
        #[cfg(test)]
        {
            aux.reached = [0; 4];
        }
        self.refresh(aux, poses, slop, true);
    }

    /// Recompute gaps and effective mass axes from compact `poses`, matching
    /// `Row::refresh` bit for bit.
    #[inline(never)]
    pub(crate) fn refresh(
        &mut self,
        aux: &mut PackAux,
        poses: &[BodyPose],
        slop: f32,
        start: bool,
    ) {
        let poses = &poses[..=max_end(&self.ends)];
        let mut cos = [ZERO; 2];
        let mut sin = [ZERO; 2];
        let mut px = [ZERO; 2];
        let mut py = [ZERO; 2];
        for e in 0..2 {
            for k in 0..L {
                let pose = poses[self.ends[e][k] as usize];
                px[e].0[k] = pose.p.x;
                py[e].0[k] = pose.p.y;
                cos[e].0[k] = pose.rot.x;
                sin[e].0[k] = pose.rot.y;
            }
        }
        let radii = aux.disc_radius;
        let rounded = not(and(radii[0].eq(ZERO), radii[1].eq(ZERO)));
        let arms = [0, 1].map(|e| {
            let c = cos[e];
            let s = sin[e];
            let ox = if rounded == ALL_OFF {
                ZERO
            } else {
                self.nx * radii[e]
            };
            let oy = if rounded == ALL_OFF {
                ZERO
            } else {
                self.ny * radii[e]
            };
            aux.anchors[e].map(|[x, y]| {
                let vx = c * x - s * y;
                let vy = s * x + c * y;
                if rounded == ALL_OFF {
                    return [vx, vy];
                }
                if e == 0 {
                    [select(rounded, vx + ox, vx), select(rounded, vy + oy, vy)]
                } else {
                    [select(rounded, vx - ox, vx), select(rounded, vy - oy, vy)]
                }
            })
        });
        let dx = px[1] - px[0];
        let dy = py[1] - py[0];
        let geom = [0, 1].map(|p| {
            (ZERO + (dx + (arms[1][p][0] - arms[0][p][0])) * self.nx)
                + (dy + (arms[1][p][1] - arms[0][p][1])) * self.ny
        });
        aux.geom_gap = geom;
        let slop = F::splat(slop);
        if start {
            aux.touching = and(
                self.swept,
                or(geom[0].le(slop), and(self.two, geom[1].le(slop))),
            );
        }
        self.gap = geom;
        #[cfg(test)]
        {
            let lanes = [ALL_ON, rounded, aux.touching, aux.thin];
            for (n, lanes) in aux.reached.iter_mut().zip(lanes) {
                *n += u32::from(lanes != ALL_OFF);
            }
        }
        if or(aux.touching, aux.thin) != ALL_OFF {
            let tolerance = select(aux.touching, slop, select(aux.thin, EPS_F32, ZERO));
            for (p, gap) in geom.into_iter().enumerate() {
                let near = and(gap.gt(ZERO), gap.le(tolerance));
                let open = mask(|k| !aux.closing_gap[k][p]);
                self.gap[p] = select(and(near, open), ZERO, gap);
            }
        }
        let mass = self.inv_mass[0] + self.inv_mass[1];
        for (dir, arm, diag, off) in [
            (
                [self.nx, self.ny],
                &mut self.n_arm,
                &mut self.n_diag,
                &mut self.n_off,
            ),
            (
                [self.tx, self.ty],
                &mut self.t_arm,
                &mut self.t_diag,
                &mut self.t_off,
            ),
        ] {
            *arm = arms.map(|points| points.map(|[x, y]| x * dir[1] - y * dir[0]));
            let [a, b] = *arm;
            let u = a.map(|x| x * self.inv_inertia[0]);
            let v = b.map(|x| x * self.inv_inertia[1]);
            *diag = [0, 1].map(|p| (mass + a[p] * u[p]) + b[p] * v[p]);
            *off = (mass + a[0] * u[1]) + b[0] * v[1];
        }
        aux.max_arm = self.n_arm.map(|[x, y]| {
            let x = abs_f(x);
            let ym = abs_f(y);
            select(
                self.two,
                F([
                    x.0[0].max(ym.0[0]),
                    x.0[1].max(ym.0[1]),
                    x.0[2].max(ym.0[2]),
                    x.0[3].max(ym.0[3]),
                ]),
                x,
            )
        });
    }

    /// Warm-start impulses in lanes, matching `Row::warm` bit for bit.
    #[inline(never)]
    pub(crate) fn warm(&mut self, vels: &mut [BodyVel]) {
        #[cfg(target_arch = "wasm32")]
        self.warm_points::<false>(vels);
        #[cfg(not(target_arch = "wasm32"))]
        if self.len as usize == L && self.swept == ALL_OFF {
            self.warm_points::<true>(vels);
        } else {
            self.warm_points::<false>(vels);
        }
    }

    #[inline(never)]
    fn warm_points<const FULL: bool>(&mut self, vels: &mut [BodyVel]) {
        let mut ends = Ends::load(&self.ends, vels);
        let m0 = self.gap[0].le(ZERO);
        let m1 = self.gap[1].le(ZERO);
        self.t[0] = select(m0, self.t[0], ZERO);
        self.t[1] = select(m1, self.t[1], ZERO);
        if !FULL && self.swept != ALL_OFF {
            self.j[0] = select(and(not(m0), self.swept), ZERO, self.j[0]);
            self.j[1] = select(and(not(m1), self.swept), ZERO, self.j[1]);
        }
        let active = if FULL { ALL_ON } else { self.active() };
        let len = if FULL { L } else { self.len as usize };
        ends.apply(self, active, self.j, self.t);
        ends.store(&self.ends, len, vels);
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
                let bound = (va + wa * aux.max_arm[0].0[k]) + (vz + wz * aux.max_arm[1].0[k]);
                let long = self.nx.0[k].abs() > 1. || self.ny.0[k].abs() > 1.;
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
            let a = vels[self.ends[0][k] as usize];
            let z = vels[self.ends[1][k] as usize];
            let n = V::new(self.nx.0[k], self.ny.0[k]);
            let base = (z.v - a.v).dot(n);
            let swept_rest = self.swept[k] != 0 && aux.restitution[k] > 0.;
            for p in 0..count {
                let vn = base + self.n_arm[1][p].0[k] * z.spin - self.n_arm[0][p].0[k] * a.spin;
                let gap = aux.geom_gap[p].0[k];
                let mut resp = self.responded[p][k] != 0;
                may_bounce |= capture_point_2d(
                    vn,
                    gap,
                    swept_rest,
                    h,
                    threshold,
                    &mut aux.closing_gap[k][p],
                    &mut aux.approach[k][p],
                    &mut resp,
                );
                if !resp {
                    self.responded[p][k] = 0;
                }
                if aux.closing_gap[k][p] {
                    has_closing = true;
                    self.gap[p].0[k] = gap;
                }
            }
        }
        aux.has_closing = has_closing;
        aux.may_bounce = may_bounce;
        may_bounce
    }

    /// Apply restitution for packs with a captured approach past `threshold`.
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
            let n = V::new(self.nx.0[k], self.ny.0[k]);
            let rest = aux.restitution[k];
            for p in 0..count {
                let approach = aux.approach[k][p];
                if approach >= -c.restitution_threshold {
                    continue;
                }
                if self.responded[p][k] == 0 {
                    still = true;
                    continue;
                }
                if bounce_point_2d(
                    ba,
                    bz,
                    &mut va,
                    &mut vz,
                    n,
                    [self.n_arm[0][p].0[k], self.n_arm[1][p].0[k]],
                    self.n_diag[p].0[k],
                    rest,
                    approach,
                    aux.geom_gap[p].0[k],
                ) {
                    aux.approach[k][p] = f32::INFINITY;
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
                .any(|p| self.j[p].0[k] > 0. && aux.geom_gap[p].0[k] <= self.depth.0[k])
    }

    /// Write final impulses back to `rows` once after all substeps.
    pub(crate) fn writeback(&self, aux: &PackAux, rows: &mut [Row]) {
        for k in 0..self.len as usize {
            let r = &mut rows[aux.rows[k] as usize];
            r.j = V::new(self.j[0].0[k], self.j[1].0[k]);
            r.t = V::new(self.t[0].0[k], self.t[1].0[k]);
        }
    }
}

/// Rare normal-block fallback: boundary clamping, single-point exact order, or
/// singular sequential solve.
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
    rhs0: F,
    rhs1: F,
    xx: F,
    xy: F,
    yy: F,
    old0: F,
    old1: F,
    s0: (F, F, F, F),
    s1: (F, F, F, F),
) -> (F, F) {
    // Active-set boundary for regular 2x2 block: match `Axis::normal`.
    let one0 = up(rhs0.div_on(block, xx), ZERO);
    let one1 = up(rhs1.div_on(block, yy), ZERO);
    let take0 = (xy * one0).ge(rhs1);
    let take1 = (xy * one1).ge(rhs0);
    let blk_u = select(both, u0, select(take0, one0, ZERO));
    let blk_v = select(both, v0, select(take0, ZERO, select(take1, one1, ZERO)));

    // Exact single-point binary32 order when `enabled[0] != enabled[1]`.
    let only0 = and(on0, not(on1));
    let only1 = and(not(on0), on1);
    let single = |on: M, old: F, k: F, (v, mass, decay, bias): (F, F, F, F)| {
        let nonzero = and(on, not(k.eq(ZERO)));
        let q = (-mass * (v + bias)).div_on(nonzero, k);
        select(nonzero, up(old + (q - (decay * old)), ZERO), old)
    };
    let su = single(only0, old0, xx, s0);
    let sv = single(only1, old1, yy, s1);

    // Sequential fallback when singular (`det <= 1e-6 * xx * yy`) or both off.
    let seq0_on = and(on0, not(xx.eq(ZERO)));
    let seq_u = select(
        seq0_on,
        up((rhs0 - xy * old1).div_on(seq0_on, xx), ZERO),
        old0,
    );
    let seq1_on = and(on1, not(yy.eq(ZERO)));
    let seq_v = select(
        seq1_on,
        up((rhs1 - xy * seq_u).div_on(seq1_on, yy), ZERO),
        old1,
    );

    (
        select(block, blk_u, select(only0, su, select(only1, old0, seq_u))),
        select(block, blk_v, select(only0, old1, select(only1, sv, seq_v))),
    )
}

#[inline(always)]
pub(crate) fn solve(pack: &mut Pack, vels: &mut [BodyVel], c: &PhysicsConfig, h: f32, relax: bool) {
    kernel::<false>(pack, vels, (c, h), relax);
}

#[cfg_attr(target_arch = "wasm32", inline)]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn soft_2d(
    pack: &Pack,
    gap: F,
    held: F,
    vn: F,
    fh: F,
    (max_push, rest_thresh): (F, F),
    relax: bool,
) -> (F, F, F) {
    if relax {
        return (ONE, ZERO, ZERO);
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
        bias = select(open, gap / fh, bias);
    }
    (mass, decay, bias)
}

#[inline(always)]
fn axis_speed(dv: F, arm: [[F; 2]; 2], spin: [F; 2]) -> [F; 2] {
    [
        dv + arm[1][0] * spin[1] - arm[0][0] * spin[0],
        dv + arm[1][1] * spin[1] - arm[0][1] * spin[0],
    ]
}

#[inline(never)]
fn kernel<const SEED: bool>(
    pack: &mut Pack,
    vels: &mut [BodyVel],
    (c, h): (&PhysicsConfig, f32),
    relax: bool,
) {
    #[cfg(target_arch = "wasm32")]
    {
        solve_points::<SEED, false, false>(pack, vels, (c, h), relax);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let full = pack.len as usize == L && pack.swept == ALL_OFF && pack.two == ALL_ON;
        match (full, relax) {
            (true, true) => solve_points::<SEED, true, true>(pack, vels, (c, h), true),
            (true, false) => solve_points::<SEED, true, false>(pack, vels, (c, h), false),
            (false, true) => solve_points::<SEED, false, true>(pack, vels, (c, h), true),
            (false, false) => solve_points::<SEED, false, false>(pack, vels, (c, h), false),
        }
    }
}

#[inline(never)]
fn solve_points<const SEED: bool, const FULL: bool, const RELAX: bool>(
    pack: &mut Pack,
    vels: &mut [BodyVel],
    (c, h): (&PhysicsConfig, f32),
    relax_arg: bool,
) {
    let relax = if cfg!(target_arch = "wasm32") {
        relax_arg
    } else {
        RELAX
    };
    let mut ends = Ends::load(&pack.ends, vels);
    let act = if FULL { ALL_ON } else { pack.active() };
    let two = if FULL { ALL_ON } else { pack.two };
    let len = if FULL { L } else { pack.len as usize };
    let dvx = ends.vx[1] - ends.vx[0];
    let dvy = ends.vy[1] - ends.vy[0];
    let dv_n = dvx * pack.nx + dvy * pack.ny;
    let [vn0, vn1] = axis_speed(dv_n, pack.n_arm, ends.spin);

    let (xx, xy, yy) = (pack.n_diag[0], pack.n_off, pack.n_diag[1]);
    let (old_j0, old_j1) = (pack.j[0], pack.j[1]);
    let spec_ok = if relax {
        ALL_OFF
    } else if FULL {
        ALL_ON
    } else {
        not(pack.swept)
    };
    let on0 = and(act, or(pack.gap[0].le(ZERO), spec_ok));
    let on1 = and(act, and(two, or(pack.gap[1].le(ZERO), spec_ok)));
    let single0 = xx * old_j0;
    let single1 = yy * old_j1;
    let seed0 = select(on1, single0 + old_j1 * xy, single0);
    let seed1 = select(on0, single1 + old_j0 * xy, single1);

    let fh = F::splat(h);
    let bounds = (
        F::splat(c.max_push_out_speed),
        F::splat(c.restitution_threshold),
    );
    let (m0, d0, b0) = soft_2d(pack, pack.gap[0], seed0, vn0, fh, bounds, relax);
    let (m1, d1, b1) = soft_2d(pack, pack.gap[1], seed1, vn1, fh, bounds, relax);
    let rhs = |seed: F, v: F, mass: F, decay: F, bias: F| -> F {
        if SEED {
            (seed - decay * seed) - mass * (v + bias)
        } else {
            seed - mass * (v + bias) - decay * seed
        }
    };
    let rhs0 = rhs(seed0, vn0, m0, d0, b0);
    let rhs1 = rhs(seed1, vn1, m1, d1, b1);

    let det = xx * yy - xy * xy;
    let block = and(and(on0, on1), det.gt(EPS_1E6 * xx * yy));
    let u0 = (yy * rhs0 - xy * rhs1).div_on(block, det);
    let v0 = (xx * rhs1 - xy * rhs0).div_on(block, det);
    let both = and(block, and(u0.ge(ZERO), v0.ge(ZERO)));
    let (j0, j1) = if both == ALL_ON {
        (u0, v0)
    } else {
        normal_fallback(
            block,
            both,
            on0,
            on1,
            u0,
            v0,
            rhs0,
            rhs1,
            xx,
            xy,
            yy,
            old_j0,
            old_j1,
            (vn0, m0, d0, b0),
            (vn1, m1, d1, b1),
        )
    };
    let (old_t0, old_t1) = (pack.t[0], pack.t[1]);
    let live = and(
        act,
        not(and(
            and(j0.eq(ZERO), j1.eq(ZERO)),
            and(
                and(old_j0.eq(ZERO), old_j1.eq(ZERO)),
                and(old_t0.eq(ZERO), old_t1.eq(ZERO)),
            ),
        )),
    );
    if live == ALL_OFF {
        return;
    }
    let dj0 = j0 - old_j0;
    let dj1 = j1 - old_j1;
    pack.responded[0] = or(pack.responded[0], and(live, dj0.gt(ZERO)));
    pack.responded[1] = or(pack.responded[1], and(live, dj1.gt(ZERO)));
    pack.j[0] = select(live, j0, old_j0);
    pack.j[1] = select(live, j1, old_j1);

    // Tangential velocities, coupled only through angular response to `dj`.
    let wf0 = (pack.n_arm[0][0] * dj0 + pack.n_arm[0][1] * dj1) * pack.inv_inertia[0];
    let wf1 = (pack.n_arm[1][0] * dj0 + pack.n_arm[1][1] * dj1) * pack.inv_inertia[1];
    let dv_t = dvx * pack.tx + dvy * pack.ty;
    let [base_t0, base_t1] = axis_speed(dv_t, pack.t_arm, ends.spin);
    let vt0 = base_t0 + pack.t_arm[0][0] * wf0 + pack.t_arm[1][0] * wf1;
    let vt1 = base_t1 + pack.t_arm[0][1] * wf0 + pack.t_arm[1][1] * wf1;

    let mut lim0 = j0 * pack.mu;
    let mut lim1 = j1 * pack.mu;
    let share = and(two, up(pack.gap[0], pack.gap[1]).le(F::splat(c.slop)));
    let share0 = and(share, and(pack.gap[0].le(ZERO), pack.gap[1].gt(ZERO)));
    let share1 = and(share, and(pack.gap[1].le(ZERO), pack.gap[0].gt(ZERO)));
    if or(share0, share1) != ALL_OFF {
        lim0 = select(share0, lim0 + up(lim1 - abs_f(old_t1), ZERO), lim0);
        lim1 = select(share1, lim1 + up(lim0 - abs_f(old_t0), ZERO), lim1);
    }

    let (td0, td1, toff) = (pack.t_diag[0], pack.t_diag[1], pack.t_off);
    let fon0 = and(live, and(pack.gap[0].le(ZERO), td0.gt(ZERO)));
    let mut x = select(
        fon0,
        clamp_lane(old_t0 - vt0.div_on(fon0, td0), -lim0, lim0),
        old_t0,
    );
    let v1 = vt1 + toff * (x - old_t0);
    let fon1 = and(live, and(pack.gap[1].le(ZERO), td1.gt(ZERO)));
    let y = select(
        fon1,
        clamp_lane(old_t1 - v1.div_on(fon1, td1), -lim1, lim1),
        old_t1,
    );
    let redo = and(and(live, two), and(not(y.eq(old_t1)), abs_f(y).eq(lim1)));
    if redo != ALL_OFF {
        let fon_r = and(redo, fon0);
        let x2 = clamp_lane(
            old_t0 - (vt0 + toff * (y - old_t1)).div_on(fon_r, td0),
            -lim0,
            lim0,
        );
        x = select(fon_r, x2, x);
    }
    let dt0 = x - old_t0;
    let dt1 = y - old_t1;
    ends.apply(pack, live, [dj0, dj1], [dt0, dt1]);
    pack.t[0] = select(live, x, old_t0);
    pack.t[1] = select(live, y, old_t1);
    ends.store(&pack.ends, len, vels);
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

    /// The scalar reference of a batched step: the step's gathered rows and
    /// bodies, moved by the scalar row operations alone in the batches' order,
    /// and by the drift the step applies to the bodies. Nothing in it is read
    /// from a pack.
    #[derive(Default)]
    pub(crate) struct Shadow {
        rows: Vec<Row>,
        bodies: Vec<Body>,
        slop: f32,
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

    /// The longest arm at each end, as the scalar row's arms give it.
    fn reach(r: &Row) -> [f32; 2] {
        let [x, y] = r.normal.arm;
        if r.count > 1 {
            [x.x.abs().max(x.y.abs()), y.x.abs().max(y.y.abs())]
        } else {
            [x.x.abs(), y.x.abs()]
        }
    }

    /// Every value a contact row holds for its pack's operations, in the
    /// scalar row's form; `reach` is each end's longest arm.
    fn bits(
        r: &Row,
        reach: [f32; 2],
        masses: [[f32; 2]; 2],
        slop: f32,
        threshold: f32,
    ) -> Vec<u32> {
        let mut out = Vec::with_capacity(64);
        for ax in [&r.normal, &r.tangent] {
            let [x, y] = ax.arm;
            out.extend([x.x, x.y, y.x, y.y, ax.diag.x, ax.diag.y, ax.off].map(same));
        }
        let t = tangent_2d(r.n);
        out.extend([r.n.x, r.n.y, t.x, t.y, r.mu, r.depth, r.restitution].map(same));
        let soft = r.coeff.unwrap_or(SoftCoeffs::HARD);
        out.extend([soft.mass_scale, soft.impulse_scale, soft.bias_rate].map(same));
        for e in 0..2 {
            out.extend([masses[e][0], masses[e][1], r.disc_radius[e]].map(same));
            out.extend(r.anchors[e].iter().flat_map(|a| [a.x, a.y]).map(same));
            out.push(r.ids[e] as u32);
        }
        out.extend([r.gap.x, r.gap.y, r.geometric_gap.x, r.geometric_gap.y].map(same));
        out.extend([r.j.x, r.j.y, r.t.x, r.t.y].map(same));
        out.extend(r.approach.map(|a| approach(a, threshold)));
        let flags = [r.closing_gap, r.responded, [r.touching, r.swept]];
        out.extend(flags.iter().flatten().map(|&f| u32::from(f)));
        let thin = r.depth > 0. && r.depth < slop;
        out.extend([r.count as u32, u32::from(thin)]);
        out.extend(reach.map(same));
        out
    }

    /// Lane `k` of a pack in the scalar row's form, over the row it was filled
    /// from, so a value the pack does not hold reads as the row's.
    fn lane(pack: &Pack, aux: &PackAux, k: usize, row: &Row) -> (Row, [[f32; 2]; 2]) {
        let mut r = *row;
        let axis = |arm: &[[F; 2]; 2], diag: &[F; 2], off: F| Axis {
            arm: [0, 1].map(|e| V::new(arm[e][0].0[k], arm[e][1].0[k])),
            diag: V::new(diag[0].0[k], diag[1].0[k]),
            off: off.0[k],
        };
        r.normal = axis(&pack.n_arm, &pack.n_diag, pack.n_off);
        r.tangent = axis(&pack.t_arm, &pack.t_diag, pack.t_off);
        r.n = V::new(pack.nx.0[k], pack.ny.0[k]);
        r.mu = pack.mu.0[k];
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
        let masses = [0, 1].map(|e| [pack.inv_mass[e].0[k], pack.inv_inertia[e].0[k]]);
        for e in 0..2 {
            r.ids[e] = pack.ends[e][k] as usize;
            r.disc_radius[e] = aux.disc_radius[e].0[k];
            r.anchors[e] = aux.anchors[e].map(|[x, y]| V::new(x.0[k], y.0[k]));
        }
        r.gap = V::new(pack.gap[0].0[k], pack.gap[1].0[k]);
        let [g0, g1] = aux.geom_gap.map(|v| v.0[k]);
        r.geometric_gap = V::new(g0, g1);
        r.j = V::new(pack.j[0].0[k], pack.j[1].0[k]);
        r.t = V::new(pack.t[0].0[k], pack.t[1].0[k]);
        r.approach = aux.approach[k];
        r.closing_gap = aux.closing_gap[k];
        r.responded = [0, 1].map(|p| pack.responded[p][k] != 0);
        r.touching = aux.touching[k] != 0;
        r.swept = pack.swept[k] != 0;
        r.count = aux.counts[k] as usize;
        if pack.two[k] != u32::from(r.count == 2).wrapping_neg() || k >= pack.len as usize {
            r.count = usize::MAX;
        }
        (r, masses)
    }

    impl Shadow {
        /// Take the step's gathered rows and bodies before any is prepared.
        pub(crate) fn begin(&mut self, rows: &[Row], b: &[Body], c: PhysicsConfig) {
            self.rows.clear();
            self.rows.extend_from_slice(rows);
            self.bodies.clear();
            self.bodies.extend_from_slice(b);
            self.slop = c.slop;
            self.threshold = c.restitution_threshold;
        }

        /// Run `scalar` on the reference's rows of group `g`, then compare its
        /// pack, or its lone row, and its bodies.
        #[allow(clippy::too_many_arguments)]
        pub(in crate::solver) fn group(
            &mut self,
            op: Op,
            g: &Group,
            (packs, aux): (&mut [Pack], &mut [PackAux]),
            rows: &[Row],
            vels: &mut [BodyVel],
            poses: &[BodyPose],
            scalar: impl FnMut(&mut Row, &mut [Body]),
        ) {
            let p = g.pack as usize;
            let pack = if g.lanes {
                Some((&mut packs[p], &mut aux[p]))
            } else {
                None
            };
            self.after(op, g.rows(), pack, rows, vels, poses, scalar);
        }

        #[allow(clippy::too_many_arguments)]
        fn after(
            &mut self,
            op: Op,
            group: &[usize],
            pack: Option<(&mut Pack, &mut PackAux)>,
            rows: &[Row],
            vels: &mut [BodyVel],
            poses: &[BodyPose],
            mut scalar: impl FnMut(&mut Row, &mut [Body]),
        ) {
            for &i in group {
                scalar(&mut self.rows[i], &mut self.bodies);
            }
            let (slop, threshold) = (self.slop, self.threshold);
            if let Some((pack, aux)) = pack {
                self.perturb(op, pack, aux, vels);
                assert!(pack.len as usize == group.len(), "{op:?}: pack length");
                for (k, &i) in group.iter().enumerate() {
                    let (got, masses) = lane(pack, aux, k, &rows[i]);
                    let want = &self.rows[i];
                    assert!(
                        aux.rows[k] as usize == i
                            && bits(&got, aux.max_arm.map(|v| v.0[k]), masses, slop, threshold)
                                == bits(want, reach(want), self.masses(want), slop, threshold),
                        "{op:?}: lane {k} of row {i} differs from the scalar row"
                    );
                }
            } else {
                for &i in group {
                    let (masses, want) = (self.masses(&self.rows[i]), &self.rows[i]);
                    assert!(
                        bits(&rows[i], reach(&rows[i]), masses, slop, threshold)
                            == bits(want, reach(want), masses, slop, threshold),
                        "{op:?}: row {i} differs from the scalar row"
                    );
                }
            }
            for &i in group {
                for id in self.rows[i].ids {
                    self.body(op, id, vels, poses);
                }
            }
        }

        fn masses(&self, r: &Row) -> [[f32; 2]; 2] {
            r.ids.map(|id| {
                let m = self.bodies[id].mass;
                [m.inv_mass, m.inv_inertia]
            })
        }

        fn body(&self, op: Op, id: usize, vels: &[BodyVel], poses: &[BodyPose]) {
            let body = &self.bodies[id];
            let want = [
                body.v.x, body.v.y, body.spin, body.p.x, body.p.y, body.rot.x, body.rot.y,
            ];
            let (v, pose) = (vels[id], poses[id]);
            let got = [
                v.v.x, v.v.y, v.spin, pose.p.x, pose.p.y, pose.rot.x, pose.rot.y,
            ];
            assert!(
                want.map(same) == got.map(same),
                "{op:?}: body {id} differs from the scalar rows"
            );
        }

        /// Every body's velocity and pose against the reference.
        pub(crate) fn bodies(&self, op: Op, vels: &[BodyVel], poses: &[BodyPose]) {
            for id in 0..self.bodies.len() {
                self.body(op, id, vels, poses);
            }
        }

        /// The step's acceleration of every body, then every body compared.
        pub(crate) fn accelerate(&mut self, g: V, h: f32, vels: &[BodyVel], poses: &[BodyPose]) {
            for body in &mut self.bodies {
                body.accelerate(g, h);
            }
            self.bodies(Op::Velocity, vels, poses);
        }

        /// The bodies after the step's drift, which the reference shares.
        pub(crate) fn drifted(&mut self, b: &[Body]) {
            self.bodies.clear();
            self.bodies.extend_from_slice(b);
        }

        /// The held supports' relaxation on the reference's rows and bodies.
        pub(crate) fn held(
            &mut self,
            ccd: &mut crate::ccd::Drift,
            sequence: &[usize],
            vels: &[BodyVel],
            poses: &[BodyPose],
        ) {
            let rows = &self.rows;
            let order = |k: usize| sequence[k];
            ccd.relax_held_supports(&mut self.bodies, rows, order, |r| rows[r].bears_load());
            self.bodies(Op::Bounce, vels, poses);
        }

        /// The impulses the step leaves in its rows.
        pub(crate) fn finish(&self, rows: &[Row]) {
            for (i, (got, want)) in rows.iter().zip(&self.rows).enumerate() {
                let held = |r: &Row| [r.j.x, r.j.y, r.t.x, r.t.y].map(same);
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
                Op::Prepare if self.reach_seed => flip(&mut aux.max_arm[0].0[k]),
                Op::Prepare | Op::Refresh => flip(&mut pack.n_diag[0].0[k]),
                Op::Capture => aux.closing_gap[k][0] = !aux.closing_gap[k][0],
                Op::Warm => flip(&mut pack.t[0].0[k]),
                Op::Velocity | Op::RelaxFirst | Op::Relax => flip(&mut pack.j[0].0[k]),
                Op::Bounce => flip(&mut vels[pack.ends[1][k] as usize].v.x),
            }
        }
    }
}
