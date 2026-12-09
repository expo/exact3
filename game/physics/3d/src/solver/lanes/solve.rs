use super::*;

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
pub(super) fn kernel<const SEED: bool>(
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
            } else if FULL {
                ALL_ON
            } else {
                not(pack.swept)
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
