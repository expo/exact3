//! Planar lanes against the scalar row they stand for, on generated groups and
//! whole worlds, bit for bit.
use super::*;

struct Mix(u64);
impl Mix {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2. - 1.
    }
}

fn group(m: &mut Mix, len: usize, case: usize) -> (Vec<Row>, Vec<Body>) {
    let bodies: Vec<Body> = (0..2 * len)
        .map(|i| {
            let mut b = Body::default();
            let low = i % 2 == 1;
            let kind = if low { (case + i / 2) % 4 } else { 0 };
            b.rigid.motion_kind = match kind {
                2 => 0,
                3 => 1,
                _ => 2,
            };
            let ang = m.next();
            b.rot = V::new(ang.cos(), ang.sin()).normalize_or_zero();
            if b.dynamic() {
                b.mass.inv_mass = 0.5 + m.next().abs();
                if kind != 1 {
                    b.mass.inv_inertia = 0.3 + m.next().abs();
                }
            }
            let moving = if b.rigid.motion_kind == 0 { 0. } else { 1. };
            b.v = V::new(m.next(), m.next()) * moving;
            b.spin = m.next() * moving;
            if kind == 3 {
                b.v = V::new(-0., m.next());
                b.spin = -0.;
            }
            b.p = V::new(m.next(), m.next());
            b
        })
        .collect();
    let mut rows = Vec::new();
    for k in 0..len {
        let (high, low) = (2 * k, 2 * k + 1);
        let n = V::new(m.next() * 0.4, 1.).normalize_or_zero();
        let count = 1 + (case + k) % 2;
        let mut r = Row {
            ids: [low, high],
            n,
            mu: if m.next() > -0.6 { m.next().abs() } else { 0. },
            count,
            swept: m.next() > 0.5,
            depth: 0.005,
            coeff: Some(SoftCoeffs::compute(1. / 240., 30., 1.)),
            ..Default::default()
        };
        for i in 0..count {
            let arm = V::new(0.5 * m.next(), 0.4 * m.next());
            let depth = 0.02 * m.next();
            r.anchors[0][i] = unrotate(bodies[low].rot, arm);
            r.anchors[1][i] = unrotate(bodies[high].rot, arm - n * depth);
        }
        r.j = V::new(
            if m.next() > 0. { m.next().abs() } else { 0. },
            if count == 2 && m.next() > 0. {
                m.next().abs()
            } else {
                0.
            },
        );
        r.t = V::new(0.1 * m.next(), if count == 2 { 0.1 * m.next() } else { 0. });
        r.refresh(&bodies, PhysicsConfig::default().slop, true);
        rows.push(r);
    }
    (rows, bodies)
}

fn bits(rows: &[Row], bodies: &[Body]) -> Vec<u32> {
    let same = |x: f32| {
        if x.is_nan() {
            f32::NAN.to_bits()
        } else {
            norm_zero(x).to_bits()
        }
    };
    let mut out = Vec::new();
    for r in rows {
        out.extend([r.j.x, r.j.y, r.t.x, r.t.y].map(same));
        out.extend(r.responded.map(u32::from));
    }
    for b in bodies {
        out.extend([b.v.x, b.v.y, b.spin].map(same));
    }
    out
}

fn compare<const SEED: bool>(cases: usize) -> u64 {
    let (c, h) = (PhysicsConfig::default(), 1. / 240.);
    let mut m = Mix(13);
    let mut differ = 0;
    for case in 0..cases {
        let (rows, bodies) = group(&mut m, 2 + case % 3, case);
        for relax in [false, true] {
            let (mut scalar, mut sb) = (rows.clone(), bodies.clone());
            let (mut wide, mut wb) = (rows.clone(), bodies.clone());
            for r in &mut scalar {
                r.solve_inner(&mut sb, c, h, relax);
            }
            let poses: Vec<BodyPose> = wb.iter().map(|b| BodyPose { p: b.p, rot: b.rot }).collect();
            let mut vels: Vec<BodyVel> = wb
                .iter()
                .map(|b| BodyVel {
                    v: b.v,
                    spin: b.spin,
                })
                .collect();
            let mut pack = Pack::default();
            let mut aux = PackAux::default();
            let grp: Vec<usize> = (0..rows.len()).collect();
            pack.fill(&mut aux, &wide, &grp, &wb, &poses, c.slop);
            kernel::<SEED>(&mut pack, &mut vels, (&c, h), relax);
            pack.writeback(&aux, &mut wide);
            for (k, r) in wide.iter_mut().enumerate() {
                r.responded = [pack.responded[0][k] != 0, pack.responded[1][k] != 0];
            }
            for (body, vel) in wb.iter_mut().zip(&vels) {
                body.v = vel.v;
                body.spin = vel.spin;
            }
            differ += u64::from(bits(&scalar, &sb) != bits(&wide, &wb));
        }
    }
    differ
}

#[test]
fn planar_lanes_equal_the_scalar_rows_on_generated_groups() {
    assert_eq!(compare::<false>(200), 0, "planar lanes differ from scalar");
}

#[test]
fn seeded_reassociated_planar_lanes_are_refused() {
    assert!(compare::<true>(24) > 0, "reassociated right side unnoticed");
}

#[test]
fn planar_pile_saves_the_same_bytes_wide_and_scalar() {
    use crate::step::retained::common::{block, body, scene};
    let build = |w: &mut World| {
        body(w, 0., -0.5, 0, block(20., 0.5));
        for row in 0..4 {
            for col in 0..4 {
                body(
                    w,
                    (col as f32 - 1.5) * 1.02 + (row as f32) * 0.05,
                    0.55 + row as f32 * 1.02,
                    2,
                    block(0.5, 0.5),
                );
            }
        }
    };
    let mut wide = scene();
    let mut scalar = scene();
    wide.edit(build);
    scalar.edit(build);
    scalar.edit(|w| w.capability_mut::<Physics2D>().state.2.scalar = true);
    let mut packed = 0;
    for tick in 0..30 {
        wide.step(1);
        scalar.step(1);
        assert!(wide.save() == scalar.save(), "tick {tick} saves differ");
        packed += wide.edit(|w| w.capability::<Physics2D>().state.2.packs.len());
    }
    assert!(packed > 0, "no planar rows ran through lanes");
}

/// Two overlapping circles 1.5 x 2^-75 apart along X, closing at unit speed
/// with no spin: their squared separation rounds to 2^-149, so the normal is
/// 1.0607 long and the closing speed passes a threshold of 33/32 that the
/// pack's speed bound stays under. A resting pair fills the pack's other lane.
#[test]
fn circles_a_subnormal_distance_apart_bounce_wide_as_scalar() {
    use crate::step::retained::common::{body, circle, no_gravity, scene, velocity};
    let build = |w: &mut World| {
        no_gravity(w);
        let c = *w.resource::<PhysicsConfig>();
        w.insert_resource(PhysicsConfig {
            restitution_threshold: 33. / 32.,
            ..c
        });
        let gap = 1.5 * 2f32.powi(-75);
        for (x, v) in [(0., 0.), (gap, -1.), (10., 0.), (10.99, 0.)] {
            let e = body(w, x, 0., 2, circle(0.5));
            let material = Material {
                friction: 0.5,
                restitution: 0.8,
            };
            w.insert(e, material);
            velocity(w, e, v, 0.);
        }
    };
    let mut wide = scene();
    let mut scalar = scene();
    wide.edit(build);
    scalar.edit(build);
    scalar.edit(|w| w.capability_mut::<Physics2D>().state.2.scalar = true);
    let mut packed = 0;
    for tick in 0..3 {
        wide.step(1);
        scalar.step(1);
        assert!(wide.save() == scalar.save(), "tick {tick} saves differ");
        packed += wide.edit(|w| w.capability::<Physics2D>().state.2.packs.len());
    }
    assert!(packed > 0, "no planar rows ran through lanes");
}

/// The portable strides the batched walk is charged cover what it holds: a
/// group, a pack and its auxiliary rows per row, and per body a velocity, a
/// pose, a speed pair and a batch index.
#[test]
fn portable_strides_cover_the_batched_walk() {
    use std::mem::size_of;
    assert!(size_of::<Group>() as u64 <= GROUP_BYTES);
    assert!(size_of::<Pack>() as u64 <= PACK_BYTES);
    assert!(size_of::<PackAux>() as u64 <= PACK_AUX_BYTES);
    let body = size_of::<BodyVel>() + size_of::<BodyPose>() + size_of::<(f32, f32)>() + 4;
    assert!(body as u64 <= WIDE_BODY_BYTES);
}

/// Four pairs of boxes meeting head on, apart from one another, so every
/// operation of the batched walk runs on a pack of four, and each pass runs
/// twice. Returns whether `seed` was applied.
#[cfg(physics_lanes_check)]
fn meeting(seed: Option<(check::Op, usize)>, reach_seed: bool) -> bool {
    use crate::step::retained::common::{block, body, no_gravity, scene, velocity};
    let mut sim = scene();
    sim.edit(|w| {
        no_gravity(w);
        let c = *w.resource::<PhysicsConfig>();
        w.insert_resource(PhysicsConfig {
            velocity_iterations: 2,
            relaxation_iterations: 2,
            ..c
        });
        let l = *w.resource::<Limits>();
        w.insert_resource(Limits {
            max_iterations: 2,
            max_relaxation_iterations: 2,
            ..l
        });
        for k in 0..4 {
            for (x, v) in [(-0.502, 2.), (0.502, -2.)] {
                let e = body(w, x, 3. * k as f32, 2, block(0.5, 0.5));
                let material = Material {
                    friction: 0.5,
                    restitution: 0.8,
                };
                w.insert(e, material);
                velocity(w, e, v, 0.);
            }
        }
        let shadow = &mut w.capability_mut::<Physics2D>().state.2.shadow;
        (shadow.seed, shadow.reach_seed) = (seed, reach_seed);
    });
    sim.step(3);
    sim.edit(|w| w.capability::<Physics2D>().state.2.shadow.seed.is_none())
}

/// Lane `k` of the first pack, changed after any one operation of the batched
/// walk, is refused by the lanes check (LLP 1188 D3).
#[cfg(physics_lanes_check)]
#[test]
fn seeded_lanes_are_refused_at_every_operation() {
    assert!(meeting(None, false), "the unseeded meeting fails");
    for op in check::Op::ALL {
        for k in 0..L {
            let run = std::panic::catch_unwind(|| meeting(Some((op, k)), false));
            let refused = run.as_ref().err().and_then(|e| {
                let text = e.downcast_ref::<String>()?;
                Some(text.contains("differs from the scalar"))
            });
            assert!(
                refused == Some(true),
                "{op:?} lane {k} unrefused: {:?}",
                run.ok()
            );
        }
    }
}

/// A one-bit change to lane `k`'s longest arm after prepare is refused by the
/// lanes check, in a pack whose bodies do not spin, where the capture bound
/// that reads the arm cannot show it (LLP 1188 D3).
#[cfg(physics_lanes_check)]
#[test]
fn a_seeded_longest_arm_is_refused_where_nothing_spins() {
    for k in 0..L {
        let run = std::panic::catch_unwind(|| meeting(Some((check::Op::Prepare, k)), true));
        let refused = run.as_ref().err().and_then(|e| {
            let text = e.downcast_ref::<String>()?;
            Some(text.contains("differs from the scalar"))
        });
        assert!(
            refused == Some(true),
            "lane {k}'s longest arm unrefused: {:?}",
            run.ok()
        );
    }
}

/// A member of the boundary family: rows over bodies, solved in packs of the
/// listed groups in order, with a row's normal terms set after it is prepared
/// where the case places them at a cutoff.
struct Case {
    name: String,
    rows: Vec<Row>,
    bodies: Vec<Body>,
    groups: Vec<Vec<usize>>,
    c: PhysicsConfig,
    /// Unused lanes hold other rows' values rather than the first row's.
    poison: bool,
    /// `(row, [xx, xy, yy])`: normal terms a row takes after it is prepared.
    terms: Vec<(usize, [f32; 3])>,
}

fn tuned(terms: &[(usize, [f32; 3])], r: &mut Row) {
    if let Some(&(_, [xx, xy, yy])) = terms.iter().find(|t| t.0 == r.locator) {
        (r.normal.diag, r.normal.off) = (V::new(xx, yy), xy);
    }
}

/// The tuned normal terms of a group's rows in its pack's lanes.
fn put(pack: &mut Pack, g: &Group, rows: &[Row], terms: &[(usize, [f32; 3])]) {
    for (k, &i) in g.rows().iter().enumerate() {
        if let Some(&(_, [xx, xy, yy])) = terms.iter().find(|t| t.0 == rows[i].locator) {
            (pack.n_diag[0].0[k], pack.n_off.0[k], pack.n_diag[1].0[k]) = (xx, xy, yy);
        }
    }
}

/// Every pack operation of a batched step on `case`, each compared with the
/// scalar rows; the first difference, if any.
fn batched(case: &Case) -> Result<(), String> {
    use check::Op;
    let run = || {
        let c = case.c;
        let h = c.dt / c.substeps as f32;
        let (mut rows, mut b) = (case.rows.clone(), case.bodies.clone());
        let mut shadow = check::Shadow::default();
        shadow.begin(&rows, &b, c);
        let mut vels: Vec<BodyVel> = b
            .iter()
            .map(|x| BodyVel {
                v: x.v,
                spin: x.spin,
            })
            .collect();
        let mut poses: Vec<BodyPose> = b.iter().map(|x| BodyPose { p: x.p, rot: x.rot }).collect();
        let groups: Vec<Group> = (case.groups.iter().enumerate())
            .map(|(p, g)| {
                let mut rows = [g[0]; L];
                rows[..g.len()].copy_from_slice(g);
                Group {
                    rows,
                    len: g.len() as u8,
                    lanes: true,
                    pack: p as u32,
                }
            })
            .collect();
        let mut packs = vec![Pack::default(); groups.len()];
        let mut aux = vec![PackAux::default(); groups.len()];
        let terms = &case.terms;
        for g in &groups {
            let p = g.pack as usize;
            let len = g.len as usize;
            let mut fill = g.rows;
            if case.poison {
                let others = (0..rows.len()).filter(|i| !g.rows().contains(i));
                for (k, i) in (len..L).zip(others) {
                    fill[k] = i;
                }
            }
            let fill = if case.poison { &fill[..] } else { g.rows() };
            packs[p].fill(&mut aux[p], &rows, fill, &b, &poses, c.slop);
            packs[p].len = len as u8;
            for k in len..L {
                packs[p].active[k] = 0;
            }
            put(&mut packs[p], g, &rows, terms);
            shadow.group(
                Op::Prepare,
                g,
                (&mut packs, &mut aux),
                &rows,
                &mut vels,
                &poses,
                |r, b| {
                    r.refresh(b, c.slop, true);
                    tuned(terms, r);
                },
            );
        }
        let speed: Vec<(f32, f32)> = vels
            .iter()
            .map(|v| (v.v.x.abs() + v.v.y.abs(), v.spin.abs()))
            .collect();
        let mut any = false;
        for g in &groups {
            let p = g.pack as usize;
            any |= packs[p].capture(&mut aux[p], &vels, &speed, h, c.restitution_threshold);
            let thr = c.restitution_threshold;
            shadow.group(
                Op::Capture,
                g,
                (&mut packs, &mut aux),
                &rows,
                &mut vels,
                &poses,
                |r, b| r.capture(b, h, thr),
            );
        }
        for g in &groups {
            packs[g.pack as usize].warm(&mut vels);
            shadow.group(
                Op::Warm,
                g,
                (&mut packs, &mut aux),
                &rows,
                &mut vels,
                &poses,
                |r, b| r.warm(b),
            );
        }
        let pass = |op,
                    relax,
                    packs: &mut Vec<Pack>,
                    aux: &mut Vec<PackAux>,
                    vels: &mut Vec<BodyVel>,
                    shadow: &mut check::Shadow,
                    poses: &[BodyPose],
                    rows: &[Row]| {
            for g in &groups {
                solve(&mut packs[g.pack as usize], vels, &c, h, relax);
                shadow.group(op, g, (packs, aux), rows, vels, poses, |r, b| {
                    r.solve_inner(b, c, h, relax)
                });
            }
        };
        for _ in 0..2 {
            pass(
                Op::Velocity,
                false,
                &mut packs,
                &mut aux,
                &mut vels,
                &mut shadow,
                &poses,
                &rows,
            );
        }
        for (body, (vel, pose)) in b.iter_mut().zip(vels.iter().zip(poses.iter_mut())) {
            (body.v, body.spin) = (vel.v, vel.spin);
            if body.dynamic() {
                body.p += body.v * h;
            }
            pose.p = body.p;
        }
        shadow.drifted(&b);
        for g in &groups {
            let p = g.pack as usize;
            packs[p].refresh(&mut aux[p], &poses, c.slop, false);
            put(&mut packs[p], g, &rows, terms);
            shadow.group(
                Op::Refresh,
                g,
                (&mut packs, &mut aux),
                &rows,
                &mut vels,
                &poses,
                |r, b| {
                    r.refresh(b, c.slop, false);
                    tuned(terms, r);
                },
            );
            solve(&mut packs[p], &mut vels, &c, h, true);
            shadow.group(
                Op::RelaxFirst,
                g,
                (&mut packs, &mut aux),
                &rows,
                &mut vels,
                &poses,
                |r, b| r.solve_inner(b, c, h, true),
            );
        }
        pass(
            Op::Relax,
            true,
            &mut packs,
            &mut aux,
            &mut vels,
            &mut shadow,
            &poses,
            &rows,
        );
        for g in &groups {
            let p = g.pack as usize;
            if any && aux[p].may_bounce {
                packs[p].bounce(&mut aux[p], &mut vels, &b, c);
            }
            shadow.group(
                Op::Bounce,
                g,
                (&mut packs, &mut aux),
                &rows,
                &mut vels,
                &poses,
                |r, b| r.bounce(b, c),
            );
        }
        for (pack, aux) in packs.iter().zip(&aux) {
            pack.writeback(aux, &mut rows);
        }
        shadow.finish(&rows);
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).map_err(|e| {
        let text = e.downcast_ref::<String>().cloned();
        format!("{}: {}", case.name, text.unwrap_or_default())
    })
}

/// The admitted magnitudes (LLP 1188 D2).
const INVERSE: f32 = exact_game_physics_core::MAX_INVERSE_MASS;
const LEAST_INVERSE: f32 = exact_game_physics_core::MIN_INVERSE_MASS;
const INERTIA: f32 = exact_game_physics_core::MAX_INVERSE_INERTIA;
const ARM: f32 = exact_game_physics_core::MAX_LEVER_ARM;
const SPEED: f32 = exact_game_physics_core::MAX_SPEED;

/// A body at `p` moving at `v` and `spin`: dynamic with inverse mass and
/// inertia `inverse`, or static where `inverse` is `None`.
fn mover(p: V, v: V, spin: f32, inverse: Option<[f32; 2]>) -> Body {
    let mut b = Body {
        rot: V::new(1., 0.),
        p,
        v,
        spin,
        ..Default::default()
    };
    match inverse {
        Some([m, i]) => {
            b.rigid.motion_kind = 2;
            (b.mass.inv_mass, b.mass.inv_inertia) = (m, i);
        }
        None => {
            b.rigid.motion_kind = 0;
            (b.v, b.spin) = (V::ZERO, 0.);
        }
    }
    b
}

/// A contact from body `a` to body `z` along `n`: a point at each arm from
/// `a`'s centre, at the gap beside it.
fn contact(b: &[Body], [a, z]: [usize; 2], n: V, points: &[(V, f32)], locator: usize) -> Row {
    let mut r = Row {
        ids: [a, z],
        n,
        count: points.len(),
        mu: 0.5,
        depth: 0.005,
        restitution: 0.5,
        coeff: Some(SoftCoeffs::compute(1. / 240., 30., 1.)),
        locator,
        ..Default::default()
    };
    for (p, &(arm, gap)) in points.iter().enumerate() {
        r.anchors[0][p] = unrotate(b[a].rot, arm);
        r.anchors[1][p] = unrotate(b[z].rot, b[a].p + arm + n * gap - b[z].p);
    }
    r
}

/// Rows placed one unit in the last place either side of each threshold and
/// cutoff the planar kernels test, in packs of one to four rows, with unused
/// lanes holding the first row's values or other rows', bodies shared between
/// packs, and magnitudes up to the largest the tiers admit.
fn family() -> Vec<Case> {
    let mut cases = Vec::new();
    let c = PhysicsConfig::default();
    let up = V::new(0., 1.);
    let step = |x: f32, ulps: i32| f32::from_bits((x.to_bits() as i32 + ulps) as u32);
    // Restitution: closing speeds at the threshold and an ulp either side, and
    // speeds whose bound over a pack rounds below the threshold the closing
    // speed rounds past (the hand-placed case first).
    // A pack's bound is over all its lanes, so the rows a bound may skip share
    // packs, and the speeds at the threshold have their own.
    for threshold in [1.6f32, 1.0, 0.25] {
        let mut speeds = vec![([0.1, -0.5], [0.2, -0.8])];
        let mut m = Mix(threshold.to_bits() as u64);
        for _ in 0..1 << 16 {
            let part = |m: &mut Mix| threshold * 0.25 * (1. + 0.25 * m.next());
            let (va, vz, wa, wz) = (part(&mut m), -part(&mut m), part(&mut m), -part(&mut m));
            let vn = (vz - va) + wz - wa;
            let bound = (va.abs() + wa.abs()) + (vz.abs() + wz.abs());
            if bound < threshold && !(vn > -threshold) && speeds.len() < 8 {
                speeds.push(([va, vz], [wa, wz]));
            }
        }
        let edge: Vec<_> = (-1..=2)
            .map(|u| ([0., -step(threshold, u)], [0., 0.]))
            .collect();
        for (n, group) in speeds.chunks(4).chain(edge.chunks(4)).enumerate() {
            let (mut rows, mut bodies) = (Vec::new(), Vec::new());
            for ([va, vz], [wa, wz]) in group.iter().copied() {
                let k = bodies.len();
                let x = 3. * k as f32;
                bodies.push(mover(V::new(x, 0.), V::new(0., va), wa, Some([1., 1.])));
                bodies.push(mover(V::new(x, 0.001), V::new(0., vz), wz, Some([1., 1.])));
                let arm = V::new(1., 0.);
                let mut r = contact(&bodies, [k, k + 1], up, &[(arm, 0.001)], rows.len());
                r.swept = rows.len() % 2 == 0;
                rows.push(r);
            }
            let groups = vec![(0..rows.len()).collect()];
            let c = PhysicsConfig {
                restitution_threshold: threshold,
                ..c
            };
            let name = format!("restitution {threshold} {n}");
            let terms = Vec::new();
            cases.push(Case {
                name,
                rows,
                bodies,
                groups,
                c,
                poison: false,
                terms,
            });
        }
    }
    // The block solve's degeneracy cutoff: diagonals of 2^65 from
    // inverse mass and inertia of 2^64 against a static body, then terms an
    // ulp either side of the cutoff at the admitted magnitudes.
    let big = 2f32.powi(64);
    let mut bodies = vec![mover(V::ZERO, V::new(0., 1.), 0., Some([big, big]))];
    bodies.push(mover(V::new(0., 0.), V::ZERO, 0., None));
    let points = [(V::new(1., 0.), -0.001), (V::new(-1., 0.), -0.001)];
    let rows = vec![contact(&bodies, [0, 1], up, &points, 0)];
    let groups = vec![vec![0]];
    let name = "degenerate block of 2^65".into();
    cases.push(Case {
        name,
        rows,
        bodies,
        groups,
        c,
        poison: false,
        terms: Vec::new(),
    });
    let diagonal = 2. * INVERSE + 2. * ARM * ARM * INERTIA;
    let mut terms = Vec::new();
    for xx in [1f32, 3. * 1024. * 1024., diagonal] {
        let yy = xx * 0.75;
        let cut = |xy: f32| xx * yy - xy * xy > 1e-6 * xx * yy;
        let (mut lo, mut hi) = (0u32, xx.to_bits());
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if cut(f32::from_bits(mid)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        for xy in [lo - 1, lo, hi, hi + 1] {
            terms.push([xx, f32::from_bits(xy), yy]);
        }
    }
    for (n, chunk) in terms.chunks(4).enumerate() {
        let mut bodies = Vec::new();
        let mut rows = Vec::new();
        for (i, t) in chunk.iter().enumerate() {
            let x = 3. * i as f32;
            bodies.push(mover(V::new(x, 0.), V::new(0.3, 0.5), 0.1, Some([1., 1.])));
            bodies.push(mover(
                V::new(x, 0.),
                V::new(-0.2, -0.5),
                -0.2,
                Some([0.5, 2.]),
            ));
            let points = [(V::new(0.5, 0.), -0.001), (V::new(-0.5, 0.), 0.)];
            rows.push(contact(&bodies, [2 * i, 2 * i + 1], up, &points, i));
            let _ = t;
        }
        let terms = chunk.iter().enumerate().map(|(i, &t)| (i, t)).collect();
        let groups = vec![(0..rows.len()).collect()];
        let name = format!("block cutoff {n}");
        cases.push(Case {
            name,
            rows,
            bodies,
            groups,
            c,
            poison: n % 2 == 1,
            terms,
        });
    }
    // The friction limit: a held tangent impulse at the limit and an ulp
    // either side, on one point and on a face sharing its limit.
    let mut rows = Vec::new();
    let mut bodies = Vec::new();
    for (i, ulps) in [-1, 0, 1, 2].into_iter().enumerate() {
        let x = 3. * i as f32;
        bodies.push(mover(V::new(x, 0.), V::ZERO, 0., Some([1., 1.])));
        bodies.push(mover(V::new(x, 0.), V::ZERO, 0., None));
        let points: &[(V, f32)] = if i < 2 {
            &[(V::new(0.5, 0.), -0.001)]
        } else {
            &[(V::new(0.5, 0.), -0.001), (V::new(-0.5, 0.), 0.004)]
        };
        let mut r = contact(&bodies, [2 * i, 2 * i + 1], up, points, i);
        r.coeff = None;
        r.j = V::new(0.75, 0.25);
        let limit = r.j.x * r.mu;
        r.t = V::new(step(limit, ulps), step(r.j.y * r.mu, -ulps));
        rows.push(r);
    }
    let groups = vec![vec![0, 1, 2, 3]];
    let name = "friction limit".into();
    cases.push(Case {
        name,
        rows,
        bodies,
        groups,
        c,
        poison: false,
        terms: Vec::new(),
    });
    // Magnitudes up to the admitted ones, sleep speeds an ulp either side,
    // packs of one to four rows and bodies shared between packs.
    let mut m = Mix(1188);
    for len in 1..=4 {
        for poison in [false, true] {
            let mut bodies = Vec::new();
            for i in 0..2 * len + 2 {
                let scale = [INVERSE, LEAST_INVERSE, 1.][i % 3];
                let sleep = step(c.linear_sleep_speed, i as i32 % 3 - 1);
                let v = if i % 4 == 3 {
                    V::new(sleep, 0.)
                } else {
                    V::new(SPEED * m.next(), SPEED * m.next())
                };
                let inverse = (i % 5 != 4).then_some([scale, INERTIA * m.next().abs()]);
                bodies.push(mover(
                    V::new(4. * ARM * i as f32, 0.),
                    v,
                    SPEED * m.next(),
                    inverse,
                ));
            }
            let mut rows = Vec::new();
            for k in 0..len + 1 {
                let ids = if k < len {
                    [2 * k, 2 * k + 1]
                } else {
                    [0, 2 * len]
                };
                let n = V::new(0.3 * m.next(), 1.).normalize_or_zero();
                let arm = |m: &mut Mix| V::new(ARM * m.next(), ARM * m.next()) * 0.7;
                let points = [
                    (arm(&mut m), 0.01 * m.next()),
                    (arm(&mut m), 0.01 * m.next()),
                ];
                let count = 1 + k % 2;
                let mut r = contact(&bodies, ids, n, &points[..count], k);
                r.swept = m.next() > 0.;
                r.j = V::new(m.next().abs(), m.next().abs());
                r.t = V::new(0.1 * m.next(), 0.1 * m.next());
                rows.push(r);
            }
            let groups = vec![(0..len).collect(), vec![len]];
            let name = format!("magnitudes, {len} rows, poisoned {poison}");
            cases.push(Case {
                name,
                rows,
                bodies,
                groups,
                c,
                poison,
                terms: Vec::new(),
            });
        }
    }
    cases
}

/// Each member of the boundary family solves wide as its scalar rows do, at
/// every pack operation, bit for bit (LLP 1188 D3).
#[test]
fn planar_packs_at_the_boundaries_equal_the_scalar_rows() {
    let differ: Vec<String> = family().iter().filter_map(|c| batched(c).err()).collect();
    assert!(
        differ.is_empty(),
        "{} differ:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

/// Row counting takes the room it is admitted: two one-point contacts in
/// gravity buckets 0 and 4095 over four bodies count their buckets only where
/// the counters fit, and take the comparison order otherwise (LLP 1188 D3).
#[test]
fn row_counting_keeps_to_its_room() {
    let mut s = SolverScratch {
        bodies: (0..4)
            .map(|_| mover(V::ZERO, V::ZERO, 0., Some([1., 1.])))
            .collect(),
        roots: (0..4).collect(),
        ..Default::default()
    };
    for (k, bucket) in [0, 4095].into_iter().enumerate() {
        let ids = [2 * k, 2 * k + 1];
        s.rows.push(Row {
            ids,
            bucket,
            count: 1,
            ..Default::default()
        });
    }
    assert_eq!(s.order_rows(2048), 0);
    assert!(s.counts.capacity() * 4 <= 2048, "counters beyond the room");
    let sorted = s.sequence.clone();
    let need = boundary::counting_bytes(4096, 4, 2, true);
    assert_eq!(s.order_rows(need), need);
    assert_eq!(s.sequence, sorted);
}

#[path = "../../../core/tests/shared/block_order.rs"]
mod block_order;
const SPATIAL: bool = false;

fn block_vector(v: exact_game_math::Vec3) -> V {
    V::new(v.x, v.y)
}

fn block_mover(p: Vec3, v: Vec3, spin: Vec3, mass: f32, inertia: [f32; 6]) -> Body {
    mover(
        block_vector(p),
        block_vector(v),
        spin.z,
        (mass > 0.).then_some([mass, inertia[2]]),
    )
}

fn seed_impulses(row: &mut Row, old: [f32; 2]) {
    row.j = V::new(old[0], old[1]);
}

fn solve_block(
    rows: &[Row; 4],
    bodies: &[Body],
    gaps: &[([f32; 2], [f32; 2]); 4],
    h: f32,
    relax: bool,
) -> [[[u32; 2]; 4]; 3] {
    let c = PhysicsConfig::default();
    let stored = |rows: [Row; 4]| rows.map(|r| [r.j.x, r.j.y].map(f32::to_bits));
    let mut scalar = *rows;
    let mut endpoints = bodies.to_vec();
    for (r, &(raw, support)) in scalar.iter_mut().zip(gaps) {
        r.refresh(&endpoints, c.slop, true);
        assert_eq!(array(r.geometric_gap), raw);
        assert_eq!(array(r.gap), support);
        r.solve_inner(&mut endpoints, c, h, relax);
    }
    let poses = bodies
        .iter()
        .map(|b| BodyPose { p: b.p, rot: b.rot })
        .collect::<Vec<_>>();
    let mut pack = Pack::default();
    let mut aux = PackAux::default();
    pack.fill(&mut aux, rows, &[0, 1, 2, 3], bodies, &poses, c.slop);
    for (k, &(raw, support)) in gaps.iter().enumerate() {
        assert_eq!(aux.geom_gap.map(|v| v.0[k]), raw);
        assert_eq!([0, 1].map(|i| pack.gap[i].0[k]), support);
    }
    let packed = [false, true].map(|seed| {
        let mut pack = pack;
        let mut vels = bodies
            .iter()
            .map(|b| BodyVel {
                v: b.v,
                spin: b.spin,
            })
            .collect::<Vec<_>>();
        if seed {
            kernel::<true>(&mut pack, &mut vels, (&c, h), relax);
        } else {
            solve(&mut pack, &mut vels, &c, h, relax);
        }
        let mut out = *rows;
        pack.writeback(&aux, &mut out);
        stored(out)
    });
    [stored(scalar), packed[0], packed[1]]
}

use crate::step::retained::common;
#[path = "../architecture/packs.rs"]
mod packs;

/// The pinned pack trace's digest and what its ticks reached: lane refreshes of a
/// pack of four rows, and of those the ones with a rounded lane, a resting swept
/// lane's band and a thin lane's band; `scalar` takes the row walk.
fn pack_trace(columns: usize, friction: f32, scalar: bool) -> (u64, [u64; 4]) {
    let mut reached = [0u64; 4];
    let digest = packs::trace(columns, friction, |tick, w| {
        let s = &mut w.capability_mut::<Physics2D>().state.2;
        if tick == 0 {
            s.scalar = scalar;
        } else if s.wide {
            assert!(!scalar, "the row walk fills no pack");
            for (pack, aux) in s.packs.iter().zip(&s.pack_aux) {
                for (sum, n) in reached.iter_mut().zip(aux.reached) {
                    *sum += u64::from(n) * u64::from(pack.len == L as u8);
                }
            }
        }
    });
    (digest, reached)
}

/// The three-architecture pin of the pack trace reaches the lane refresh of whole
/// packs with each kind of contact band, and the row walk gives the same digest.
#[test]
fn the_pinned_pack_trace_refreshes_whole_packs_and_equals_the_row_walk() {
    let pin = include_str!("../../../scripts/digests.txt")
        .lines()
        .find_map(|line| line.strip_prefix("2d-packs 0x"))
        .map(|hex| u64::from_str_radix(hex, 16).expect("the pack pin is hexadecimal"))
        .expect("the pack trace has a pin for this tier");
    let (digest, reached) = pack_trace(4, 0.5, false);
    println!("2d-packs {digest:#018x}: {reached:?} whole refreshes, rounded, resting swept, thin");
    assert_eq!(digest, pin, "pack trace through lanes");
    assert!(reached.iter().all(|&n| n > 0), "unreached: {reached:?}");
    assert_eq!(pack_trace(4, 0.5, true), (pin, [0; 4]), "row walk");
    assert_eq!(packs::digest(), pin, "unwatched");
}

#[test]
fn seeded_three_columns_refresh_no_whole_pack() {
    assert_eq!(pack_trace(3, 0.5, false).1, [0; 4]);
}
