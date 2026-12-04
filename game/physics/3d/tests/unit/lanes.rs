//! Lanes against the scalar row they stand for, on generated groups and on whole
//! worlds, bit for bit.
use super::*;
use crate::fallback_tests::common::{measured_pile, pile_floor, scene, stack, Sim};

/// A small deterministic generator.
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

/// `len` contact rows over distinct bodies, as a batch holds them: each row's low
/// end is dynamic, rotation-locked dynamic, static, or kinematic with negative
/// zeros in its velocity, by `case`; points of every count, open and closed gaps,
/// swept and frictionless rows.
fn group(m: &mut Mix, len: usize, case: usize) -> (Vec<Row>, Vec<RowPoints>, Vec<Body>) {
    let four = len == 4 && case.is_multiple_of(5);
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
            b.rot =
                Quat::from_axis_angle(V::new(m.next(), 1., m.next()).normalize_or_zero(), m.next());
            if b.dynamic() {
                b.mass.inv_mass = 0.5 + m.next().abs();
                if kind != 1 {
                    let inertia = [2., 3., 4., 0.5 * m.next(), 0.25 * m.next(), -0.5 * m.next()];
                    b.inertia = world_inv_inertia(b.rot, inertia);
                }
            }
            let moving = if b.rigid.motion_kind == 0 { 0. } else { 1. };
            b.v = V::new(m.next(), m.next(), m.next()) * moving;
            b.spin = V::new(m.next(), m.next(), m.next()) * moving;
            if kind == 3 {
                b.v = V::new(-0., m.next(), -0.);
                b.spin = V::new(-0., -0., -0.);
            }
            b.p = V::new(m.next(), m.next(), m.next());
            b
        })
        .collect();
    let mut rows = Vec::new();
    let mut rps = Vec::new();
    for k in 0..len {
        let (high, low) = (2 * k, 2 * k + 1);
        let n = V::new(m.next() * 0.3, 1., m.next() * 0.3).normalize_or_zero();
        let (t, u) = tangent_basis_3d(n);
        let mut r = Row {
            ids: [low, high],
            n,
            mu: if m.next() > -0.6 { m.next().abs() } else { 0. },
            count: if four { 4 } else { 1 + (case + k) % 4 },
            basis: [t, u],
            swept: m.next() > 0.5,
            coeff: Some(SoftCoeffs::compute(1. / 240., 30., 1.)),
            ..Default::default()
        };
        for i in 0..r.count {
            let arm = V::new(m.next(), 0.4 * m.next(), m.next());
            let depth = 0.02 * m.next();
            r.anchors[0][i] = unrotate(bodies[low].rot, arm);
            r.anchors[1][i] = unrotate(bodies[high].rot, arm - n * depth);
            r.j[i] = if m.next() > 0. { m.next().abs() } else { 0. };
            r.t[i] = [0.1 * m.next(), 0.1 * m.next()];
        }
        let mut rp = RowPoints::default();
        r.prepare(&mut rp);
        if four {
            // Exercise the common order with independently drawn arms and masses.
            rp.order = [0, 2, 1, 3];
        }
        r.refresh(&mut rp, &bodies, PhysicsConfig::default().slop);
        rows.push(r);
        rps.push(rp);
    }
    (rows, rps, bodies)
}

/// Every bit a lane writes but a zero's sign and a NaN's payload (D3).
fn bits(rows: &[Row], rps: &[RowPoints], bodies: &[Body]) -> Vec<u32> {
    let same = |x: f32| {
        if x.is_nan() {
            f32::NAN.to_bits()
        } else {
            norm_zero(x).to_bits()
        }
    };
    let mut out = Vec::new();
    for (r, rp) in rows.iter().zip(rps) {
        out.extend(r.j.map(same));
        out.extend(r.t.iter().flat_map(|t| t.map(same)));
        out.extend(rp.points.iter().map(|p| u32::from(p.responded)));
    }
    for b in bodies {
        out.extend([b.v, b.spin].iter().flat_map(|v| [v.x, v.y, v.z].map(same)));
    }
    out
}

/// The cases whose lanes differ from the scalar rows, and the visits counted: each
/// case a group of two, three or four rows in turn.
fn compare<const SEED: bool>(cases: usize) -> (u64, u64) {
    let (c, h) = (PhysicsConfig::default(), 1. / 240.);
    let mut m = Mix(7);
    let (mut differ, mut visits) = (0, 0);
    for case in 0..cases {
        let (rows, rps, bodies) = group(&mut m, 2 + case % 3, case);
        for relax in [false, true] {
            let (mut scalar, mut srp, mut sb) = (rows.clone(), rps.clone(), bodies.clone());
            let (mut wide, mut wrp, mut wb) = (rows.clone(), rps.clone(), bodies.clone());
            let expected: u64 = scalar
                .iter_mut()
                .zip(&mut srp)
                .map(|(r, rp)| r.solve_inner(rp, &mut sb, c, h, relax))
                .sum();
            let mut pack = Pack::default();
            let mut aux = PackAux::default();
            let group: Vec<usize> = (0..rows.len()).collect();
            let orders: Vec<[u8; 4]> = wrp.iter().map(|rp| rp.order).collect();
            if !pack.prepare_four(&mut aux, &wide, &group, &orders, &wb, c.slop) {
                pack.fill(&mut aux, &wide, &group, &wrp, &wb);
            }
            let mut vels: Vec<BodyVel> = wb
                .iter()
                .map(|b| BodyVel {
                    v: b.v,
                    spin: b.spin,
                })
                .collect();
            let got = kernel::<SEED>(&mut pack, &mut vels, (&c, h), relax);
            pack.writeback(&aux, &mut wide);
            for (k, rp) in wrp.iter_mut().enumerate() {
                for s in 0..wide[k].count {
                    let at = pack.slot[k][s] as usize;
                    rp.points[at].responded = pack.responded[s][k] != 0;
                }
            }
            for (body, vel) in wb.iter_mut().zip(&vels) {
                body.v = vel.v;
                body.spin = vel.spin;
            }
            assert_eq!(got, expected, "lane visits");
            visits += got;
            differ += u64::from(bits(&scalar, &srp, &sb) != bits(&wide, &wrp, &wb));
        }
    }
    (differ, visits)
}

#[test]
fn lanes_equal_the_scalar_rows_on_each_pack_length_and_endpoint_kind() {
    // Twelve groups: each length four times, each low end kind three times.
    let (differ, visits) = compare::<false>(12);
    assert_eq!(differ, 0, "lanes differ from the scalar rows");
    assert!(
        visits >= 12 * 2 * 2,
        "generated groups exercised {visits} visits"
    );
}

#[test]
fn seeded_reassociated_lanes_are_refused() {
    let (differ, _) = compare::<true>(12);
    assert!(differ > 0, "a reassociated right side went unnoticed");
}

#[test]
#[ignore = "the repeated sweep runs hourly"]
fn lanes_equal_the_scalar_rows_on_generated_groups() {
    let (differ, visits) = compare::<false>(1500);
    assert_eq!(differ, 0, "lanes differ from the scalar rows");
    assert!(
        visits >= 1500 * 2 * 2,
        "generated groups exercised {visits} visits"
    );
}

/// Two copies of a world, one through the row walk, save the same bytes after
/// every tick, `edit` applied to both before each; the batched copy.
fn same_saves(build: impl Fn(&mut World), ticks: usize, edit: impl Fn(&mut World, usize)) -> Sim {
    let mut wide = scene();
    let mut scalar = scene();
    wide.edit(&build);
    scalar.edit(&build);
    scalar.edit(|w| w.capability_mut::<Physics3D>().state.2.scalar = true);
    let mut grouped = 0;
    for tick in 0..ticks {
        wide.edit(|w| edit(w, tick));
        scalar.edit(|w| edit(w, tick));
        wide.step(1);
        scalar.step(1);
        assert!(wide.save() == scalar.save(), "tick {tick} saves differ");
        let state = |s: &mut Sim| s.edit(|w| w.capability::<Physics3D>().state.2.wide);
        assert!(
            state(&mut wide) && !state(&mut scalar),
            "each copy takes its walk"
        );
        grouped += wide.edit(|w| w.capability::<Physics3D>().state.2.packs.len());
    }
    assert!(grouped > 0, "no rows ran through lanes");
    let report = |s: &mut Sim| tool_report(s).report;
    assert!(report(&mut wide).manifolds > 0, "the world has contacts");
    wide
}

#[test]
fn boxes_sharing_a_kinematic_floor_save_the_same_bytes_wide_and_scalar() {
    same_saves(
        |w| {
            let (floor, _) = stack(w, 1, 2, true);
            pile_floor(w, floor, 0);
        },
        3,
        |_, _| {},
    );
}

#[test]
#[ignore = "release pile comparison runs hourly"]
fn the_measured_pile_saves_the_same_bytes_wide_and_scalar() {
    // The benchmark's diagonal pile, floor edit and all, for its warm-up ticks.
    let floor = std::cell::Cell::new(None);
    same_saves(
        |w| floor.set(Some(measured_pile(w).0)),
        120,
        |w, tick| pile_floor(w, floor.get().unwrap(), tick),
    );
}

/// Two overlapping spheres 1.5 x 2^-75 apart along X, closing at unit speed
/// with no spin: their squared separation rounds to 2^-149, so the normal is
/// 1.0607 long and the closing speed passes a threshold of 33/32 that the
/// pack's speed bound stays under. A resting pair fills the pack's other lane.
#[test]
fn spheres_a_subnormal_distance_apart_bounce_wide_as_scalar() {
    use crate::fallback_tests::common::{body, circle, no_gravity, velocity};
    same_saves(
        |w| {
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
        },
        3,
        |_, _| {},
    );
}

/// Pairs of boxes a hair apart separating at the linear sleep speed, an ulp
/// under it and an ulp over, and spinning about their normal at the angular
/// sleep speed likewise: their rows run in packs and change no speed, so the
/// quiet decision meets each boundary, and the batched and row walks save the
/// same quiet ticks and flags each tick.
#[test]
fn boxes_at_the_sleep_speeds_save_the_same_quiet_state_wide_and_scalar() {
    use crate::fallback_tests::common::{block, body, no_gravity};
    let c = PhysicsConfig::default();
    let step = |x: f32, ulps: i32| f32::from_bits((x.to_bits() as i32 + ulps) as u32);
    let ulps = [-1, 0, 1, -1];
    let wide = same_saves(
        |w| {
            no_gravity(w);
            let mut k = 0;
            for linear in [true, false] {
                for ulps in ulps {
                    let limit = if linear {
                        c.linear_sleep_speed
                    } else {
                        c.angular_sleep_speed
                    };
                    let speed = step(limit, ulps);
                    for side in [-1f32, 1.] {
                        let e = body(w, 0.501 * side, 3. * k as f32, 2, block(0.5, 0.5));
                        let (v, spin) = if linear {
                            ([side * speed, 0., 0.], [0.; 3])
                        } else {
                            ([0.; 3], [side * speed, 0., 0.])
                        };
                        let velocity = Velocity3D {
                            linear: v,
                            angular: spin,
                            ..Default::default()
                        };
                        crate::set(w, e, velocity);
                    }
                    k += 1;
                }
            }
        },
        c.quiet_ticks as usize + 2,
        |_, _| {},
    );
    let mut asleep = Vec::new();
    wide.world()
        .query::<&Velocity3D>()
        .for_each(|v| asleep.push(v.flags & FLAG_ASLEEP != 0));
    let below: Vec<bool> = (ulps.iter().chain(&ulps))
        .flat_map(|&u| [u < 0; 2])
        .collect();
    assert_eq!(asleep, below, "only speeds under each sleep speed sleep");
}

#[test]
fn the_row_walk_runs_where_the_batched_walk_would_not_fit() {
    let walk = |limit: u32| {
        let mut sim = scene();
        sim.edit(|w| {
            stack(w, 1, 2, true);
            w.resource_mut::<Limits>().max_scratch_bytes = limit;
        });
        let ok = sim.edit(step).is_ok();
        sim.edit(|w| {
            let s = &w.capability::<Physics3D>().state.2;
            (ok, s.wide, s.rows.len(), s.room)
        })
    };
    // What the step charges, as before batches: the limit less the room it left.
    let limit = 64 << 20;
    let (ok, wide, rows, [room, need]) = walk(limit);
    assert!(
        ok && wide && rows > 0,
        "a roomy limit takes the batched walk"
    );
    let charged = (u64::from(limit) - room) as u32;
    assert!(
        !walk(charged - 1).0,
        "a byte less than the charge is refused"
    );
    let (ok, wide, ..) = walk(charged);
    assert!(ok && !wide, "the least admitted limit takes the row walk");
    let (ok, wide, ..) = walk(charged + need as u32 - 1);
    assert!(
        ok && !wide,
        "a byte short of the batched walk takes the row walk"
    );
    let (ok, wide, ..) = walk(charged + need as u32);
    assert!(ok && wide, "room for the batched walk takes it");
}

#[test]
fn portable_strides_cover_the_batched_walk() {
    use core::mem::size_of;
    assert!(size_of::<Row>() as u64 <= ROW_BYTES);
    assert!(size_of::<Group>() as u64 <= GROUP_BYTES);
    assert!(size_of::<Pack>() as u64 <= PACK_BYTES);
    assert!(size_of::<PackAux>() as u64 <= PACK_AUX_BYTES);
    assert!(size_of::<BodyVel>() as u64 + size_of::<BodyPose>() as u64 + 8 + 4 <= WIDE_BODY_BYTES);
}

/// A world that registers no rolling resistance pays nothing for it: nothing
/// is kept beside its rows, its rows are charged the stride without rolling
/// state, and its pile takes the batched walk.
#[test]
fn an_ordinary_world_carries_no_rolling_state() {
    let mut sim = scene();
    sim.edit(|w| stack(w, 1, 2, true));
    sim.edit(step).unwrap();
    let (rolling, rolls, rows, wide) = sim.edit(|w| {
        let s = &w.capability::<Physics3D>().state.2;
        (s.rolling, s.rolls.len(), s.rows.len(), s.wide)
    });
    assert!(rows > 0 && wide, "{rows} rows, batched {wide}");
    assert!(!rolling && rolls == 0, "{rolls} rolling entries");
    assert_eq!(ROW_BYTES, 832, "the ordinary row's charge");
}

/// Four pairs of boxes meeting head on, apart from one another, so every
/// operation of the batched walk runs on a pack of four, and each pass runs
/// twice. Returns whether `seed` was applied.
#[cfg(physics_lanes_check)]
fn meeting(seed: Option<(check::Op, usize)>, reach_seed: bool) -> bool {
    use crate::fallback_tests::common::{block, body, no_gravity, velocity};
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
        let shadow = &mut w.capability_mut::<Physics3D>().state.2.shadow;
        (shadow.seed, shadow.reach_seed) = (seed, reach_seed);
    });
    sim.step(3);
    sim.edit(|w| w.capability::<Physics3D>().state.2.shadow.seed.is_none())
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
/// listed groups in order, with a row's held terms set after it is prepared
/// where the case places them at a cutoff.
struct Case {
    name: String,
    rows: Vec<Row>,
    bodies: Vec<Body>,
    groups: Vec<Vec<usize>>,
    c: PhysicsConfig,
    /// Unused lanes hold other rows' values rather than the first row's.
    poison: bool,
    /// `(row, kn, coupling, kt)`: terms a row's points take once prepared,
    /// `kn` the normal diagonals of its block's first and second points.
    terms: Vec<(usize, [f32; 2], f32, [f32; 3])>,
}

type Terms = [(usize, [f32; 2], f32, [f32; 3])];

fn tuned(terms: &Terms, r: &Row, rp: &mut RowPoints) {
    if let Some(&(_, kn, coupling, kt)) = terms.iter().find(|t| t.0 == r.locator) {
        for p in &mut rp.points[..r.count] {
            p.kt = kt;
        }
        for (s, kn) in kn.into_iter().enumerate() {
            rp.points[rp.order[s] as usize].kn = kn;
        }
        rp.coupling = [coupling; 2];
    }
}

/// Every pack operation of a batched step on `case`, each compared with the
/// scalar rows; the first difference, if any.
fn batched(case: &Case) -> Result<(), String> {
    use check::Op;
    let run = || {
        let c = case.c;
        let h = c.dt / c.substeps as f32;
        let thr = c.restitution_threshold;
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
        let points: Vec<RowPoints> = Vec::new();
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
            let mut pts = [RowPoints::default(); L];
            for (k, &i) in fill.iter().enumerate() {
                rows[i].prepare(&mut pts[k]);
                rows[i].refresh(&mut pts[k], &b, c.slop);
                tuned(terms, &rows[i], &mut pts[k]);
            }
            packs[p].fill(&mut aux[p], &rows, fill, &pts[..fill.len()], &b);
            packs[p].len = len as u8;
            let parts = (&mut packs[..], &mut aux[..], &rows[..], &points[..]);
            shadow.group(Op::Prepare, g, parts, &mut vels, 0, |r, rp, b| {
                *rp = RowPoints::default();
                r.prepare(rp);
                r.refresh(rp, b, c.slop);
                tuned(terms, r, rp);
                0
            });
        }
        let l1 = |v: V| v.x.abs() + v.y.abs() + v.z.abs();
        let speed: Vec<(f32, f32)> = vels.iter().map(|v| (l1(v.v), l1(v.spin))).collect();
        let mut any = false;
        for g in &groups {
            let p = g.pack as usize;
            any |= packs[p].capture(&mut aux[p], &vels, &speed, h, thr);
            let parts = (&mut packs[..], &mut aux[..], &rows[..], &points[..]);
            shadow.group(Op::Capture, g, parts, &mut vels, 0, |r, rp, b| {
                r.capture(rp, b, h, thr);
                0
            });
        }
        for g in &groups {
            packs[g.pack as usize].warm(&mut vels);
            let parts = (&mut packs[..], &mut aux[..], &rows[..], &points[..]);
            shadow.group(Op::Warm, g, parts, &mut vels, 0, |r, rp, b| {
                r.warm(rp, b);
                0
            });
        }
        let pass = |op,
                    relax,
                    sh: &mut check::Shadow,
                    packs: &mut [Pack],
                    aux: &mut [PackAux],
                    vels: &mut [BodyVel]| {
            for g in &groups {
                let visits = solve(&mut packs[g.pack as usize], vels, &c, h, relax);
                let parts = (&mut packs[..], &mut aux[..], &rows[..], &points[..]);
                sh.group(op, g, parts, vels, visits, |r, rp, b| {
                    r.solve_inner(rp, b, c, h, relax)
                });
            }
        };
        pass(
            Op::Velocity,
            false,
            &mut shadow,
            &mut packs,
            &mut aux,
            &mut vels,
        );
        pass(
            Op::Velocity,
            false,
            &mut shadow,
            &mut packs,
            &mut aux,
            &mut vels,
        );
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
            packs[p].refresh(&mut aux[p], &poses);
            let parts = (&mut packs[..], &mut aux[..], &rows[..], &points[..]);
            shadow.group(Op::Refresh, g, parts, &mut vels, 0, |r, rp, b| {
                r.relax_refresh(rp, b);
                0
            });
            let visits = solve(&mut packs[p], &mut vels, &c, h, true);
            let parts = (&mut packs[..], &mut aux[..], &rows[..], &points[..]);
            shadow.group(Op::RelaxFirst, g, parts, &mut vels, visits, |r, rp, b| {
                r.solve_inner(rp, b, c, h, true)
            });
        }
        pass(
            Op::Relax,
            true,
            &mut shadow,
            &mut packs,
            &mut aux,
            &mut vels,
        );
        for g in &groups {
            let p = g.pack as usize;
            if any && aux[p].may_bounce {
                packs[p].bounce(&mut aux[p], &mut vels, &b, c);
            }
            let parts = (&mut packs[..], &mut aux[..], &rows[..], &points[..]);
            shadow.group(Op::Bounce, g, parts, &mut vels, 0, |r, rp, b| {
                r.bounce(rp, b, c);
                0
            });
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

/// A body at `p` moving at `v` and `spin`: dynamic with inverse mass `m` and an
/// isotropic inverse inertia `i` where `inverse` is `Some([m, i])`, or static.
fn mover(p: V, v: V, spin: V, inverse: Option<[f32; 2]>) -> Body {
    let mut b = Body::default();
    (b.p, b.v, b.spin) = (p, v, spin);
    match inverse {
        Some([m, i]) => {
            b.rigid.motion_kind = 2;
            b.mass.inv_mass = m;
            b.inertia = world_inv_inertia(b.rot, [i, i, i, 0., 0., 0.]);
        }
        None => {
            b.rigid.motion_kind = 0;
            (b.v, b.spin) = (V::ZERO, V::ZERO);
        }
    }
    b
}

/// A contact from body `a` to body `z` along `n`: a point at each arm from
/// `a`'s centre, at the gap beside it.
fn contact(b: &[Body], [a, z]: [usize; 2], n: V, points: &[(V, f32)], locator: usize) -> Row {
    let (t, u) = tangent_basis_3d(n);
    let mut r = Row {
        ids: [a, z],
        n,
        mu: 0.5,
        depth: 0.005,
        restitution: 0.5,
        count: points.len(),
        basis: [t, u],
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

fn case(name: String, rows: Vec<Row>, bodies: Vec<Body>, groups: Vec<Vec<usize>>) -> Case {
    let (c, poison, terms) = (PhysicsConfig::default(), false, Vec::new());
    Case {
        name,
        rows,
        bodies,
        groups,
        c,
        poison,
        terms,
    }
}

/// Rows placed one unit in the last place either side of each threshold and
/// cutoff the spatial kernels test, in packs of one to four rows, with unused
/// lanes holding the first row's values or other rows', bodies shared between
/// packs, and magnitudes up to the largest the tiers admit.
fn family() -> Vec<Case> {
    let mut cases = Vec::new();
    let up = V::Y;
    let step = |x: f32, ulps: i32| f32::from_bits((x.to_bits() as i32 + ulps) as u32);
    // Restitution: closing speeds at the threshold and an ulp either side, and
    // speeds whose bound over a pack rounds below the threshold the closing
    // speed rounds past. A pack's bound is over all its lanes, so the rows a
    // bound may skip share packs.
    for threshold in [1.6f32, 1.0, 0.25] {
        let mut m = Mix(threshold.to_bits() as u64);
        let mut found: Vec<(V, V, V, V, V, V)> = Vec::new();
        let tight = V::new(0.1, -0.5, 0.2);
        let (va, vz) = (V::new(0., tight.x, 0.), V::new(0., tight.y, 0.));
        found.push((
            va,
            vz,
            V::new(-tight.z, 0., 0.),
            V::new(0.8, 0., 0.),
            V::Z,
            V::Z,
        ));
        let edge = |u: i32| {
            (
                V::ZERO,
                V::new(0., -step(threshold, u), 0.),
                V::ZERO,
                V::ZERO,
            )
        };
        // A spin across the normal at an arm across both meets the bound.
        for i in 0..1 << 16 {
            let mut part = |s: f32| V::new(s * m.next(), s * m.next(), s * m.next());
            let (mut ra, mut rb) = (part(0.4), part(0.4));
            let (mut va, mut vz) = (part(threshold * 0.2), part(threshold * 0.2));
            let (mut wa, mut wz) = (part(threshold * 0.4), part(threshold * 0.4));
            if i % 2 == 0 {
                let mut q = || threshold * 0.25 * (1. + 0.25 * m.next());
                (va, vz) = (V::new(0., q(), 0.), V::new(0., -q(), 0.));
                (wa, wz) = (V::new(-q(), 0., 0.), V::new(q(), 0., 0.));
                let mut e = || 1e-3 * m.next();
                (ra, rb) = (V::new(e(), e(), 1.), V::new(e(), e(), 1.));
                (va.x, vz.z, wa.z, wz.y) = (e(), e(), e(), e());
            }
            let vn = rel_vel(va, wa, vz, wz, [ra, rb]).dot(up);
            let l1 = |v: V| v.x.abs() + v.y.abs() + v.z.abs();
            let bound = (l1(va) + l1(wa) * l1(ra)) + (l1(vz) + l1(wz) * l1(rb));
            if bound < threshold && !(vn > -threshold) && found.len() < 8 {
                found.push((va, vz, wa, wz, ra, rb));
            }
        }
        let rows_of = |speeds: &[(V, V, V, V, V, V)], n: usize| {
            let (mut rows, mut bodies) = (Vec::new(), Vec::new());
            for &(va, vz, wa, wz, ra, rb) in speeds {
                let k = bodies.len();
                let x = 3. * k as f32;
                bodies.push(mover(V::new(x, 0., 0.), va, wa, Some([1., 1.])));
                bodies.push(mover(
                    V::new(x, 0.001, 0.) + ra - rb,
                    vz,
                    wz,
                    Some([1., 1.]),
                ));
                let mut r = contact(&bodies, [k, k + 1], up, &[(ra, 0.001)], rows.len());
                r.swept = rows.len() % 2 == 0;
                rows.push(r);
            }
            let groups = vec![(0..rows.len()).collect()];
            let mut c = case(format!("restitution {threshold} {n}"), rows, bodies, groups);
            c.c.restitution_threshold = threshold;
            c
        };
        for (n, chunk) in found.chunks(4).enumerate() {
            cases.push(rows_of(chunk, n));
        }
        let edges: Vec<_> = (-1..=2)
            .map(|u| {
                let (va, vz, wa, wz) = edge(u);
                (va, vz, wa, wz, V::ZERO, V::ZERO)
            })
            .collect();
        cases.push(rows_of(&edges, 9));
    }
    // The friction candidate's degeneracy: tangent terms of 2^65
    // from inverse mass and inertia of 2^64 against a static body, with a held
    // tangent impulse the friction limit admits.
    // The bodies start at the speeds the warm start cancels, so the friction
    // pass meets zero tangent speed and the normal impulse holds.
    let big = 2f32.powi(64);
    let mut bodies = vec![
        mover(up * 1.999, V::ZERO, V::ZERO, Some([big, big])),
        mover(V::ZERO, V::ZERO, V::ZERO, None),
    ];
    let mut r = contact(&bodies, [1, 0], up, &[(up, -0.001)], 0);
    r.coeff = None;
    r.j[0] = 2f32.powi(-64);
    r.t[0] = [0., 2f32.powi(-66)];
    let mut rp = RowPoints::default();
    r.prepare(&mut rp);
    r.refresh(&mut rp, &bodies, PhysicsConfig::default().slop);
    let mut warmed = bodies.clone();
    r.clone().warm(&rp, &mut warmed);
    (bodies[0].v, bodies[0].spin) = (-warmed[0].v, -warmed[0].spin);
    let name = "degenerate friction of 2^65".into();
    cases.push(case(name, vec![r], bodies, vec![vec![0]]));
    // Cutoffs an ulp either side: the friction solve's and the candidate's
    // degeneracy, and the normal block's, at the admitted magnitudes.
    let diagonal = 2. * INVERSE + 2. * ARM * ARM * INERTIA;
    let mut terms = Vec::new();
    for xx in [1f32, 3. * 1024. * 1024., diagonal] {
        let yy = xx * 0.75;
        let flips = [
            |xx: f32, xy: f32, yy: f32| xx * yy - xy * xy > 1e-6 * (xx * yy),
            |xx: f32, xy: f32, yy: f32| xx * yy - xy * xy > 1e-6 * xx * yy,
        ];
        for flip in flips {
            let (mut lo, mut hi) = (0u32, xx.to_bits());
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if flip(xx, f32::from_bits(mid), yy) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            for xy in [lo - 1, lo, hi, hi + 1].map(f32::from_bits) {
                terms.push(([xx, yy], [xx, xy, yy], xy));
            }
        }
    }
    for (n, chunk) in terms.chunks(4).enumerate() {
        let (mut rows, mut bodies) = (Vec::new(), Vec::new());
        for (i, _) in chunk.iter().enumerate() {
            let x = 3. * i as f32;
            let spin = V::new(0.1, -0.2, 0.3);
            bodies.push(mover(
                V::new(x, 0., 0.),
                V::new(0.3, -0.5, 0.2),
                spin,
                Some([1., 1.]),
            ));
            bodies.push(mover(
                V::new(x, 0., 0.),
                V::new(-0.2, 0.5, 0.1),
                -spin,
                Some([0.5, 2.]),
            ));
            let points = [(V::new(0.5, 0., 0.), -0.001), (V::new(-0.5, 0., 0.2), 0.)];
            let mut r = contact(&bodies, [2 * i, 2 * i + 1], up, &points, i);
            r.t[0] = [0.01, -0.02];
            r.j = [0.1, 0.2, 0., 0.];
            rows.push(r);
        }
        let mut c = case(
            format!("cutoff {n}"),
            rows,
            bodies,
            vec![(0..chunk.len()).collect()],
        );
        c.terms = (chunk.iter().enumerate())
            .map(|(i, &(kn, kt, coupling))| (i, kn, coupling, kt))
            .collect();
        c.poison = n % 2 == 1;
        cases.push(c);
    }
    // The friction limit: a held tangent impulse at the limit and an ulp
    // either side.
    let (mut rows, mut bodies) = (Vec::new(), Vec::new());
    for (i, ulps) in [-1, 0, 1, 2].into_iter().enumerate() {
        let x = 3. * i as f32;
        bodies.push(mover(V::new(x, 0., 0.), V::ZERO, V::ZERO, Some([1., 1.])));
        bodies.push(mover(V::new(x, 0., 0.), V::ZERO, V::ZERO, None));
        let mut r = contact(&bodies, [2 * i, 2 * i + 1], up, &[(V::X * 0.5, -0.001)], i);
        r.coeff = None;
        r.j[0] = 0.75;
        let limit = r.mu * r.j[0];
        r.t[0] = [step(limit * 0.6, ulps), step(limit * 0.8, -ulps)];
        rows.push(r);
    }
    cases.push(case(
        "friction limit".into(),
        rows,
        bodies,
        vec![vec![0, 1, 2, 3]],
    ));
    // Magnitudes up to the admitted ones, sleep speeds an ulp either side,
    // packs of one to four rows and bodies shared between packs.
    let c = PhysicsConfig::default();
    let mut m = Mix(1188);
    for len in 1..=4 {
        for poison in [false, true] {
            let mut bodies = Vec::new();
            for i in 0..2 * len + 2 {
                let scale = [INVERSE, LEAST_INVERSE, 1.][i % 3];
                let sleep = step(c.linear_sleep_speed, i as i32 % 3 - 1);
                let mut any = |s: f32| V::new(s * m.next(), s * m.next(), s * m.next());
                let v = if i % 4 == 3 {
                    V::new(sleep, 0., 0.)
                } else {
                    any(SPEED)
                };
                let spin = any(SPEED);
                let inverse = (i % 5 != 4).then_some([scale, INERTIA * m.next().abs()]);
                let p = V::new(4. * ARM * i as f32, 0., 0.);
                bodies.push(mover(p, v, spin, inverse));
            }
            let mut rows = Vec::new();
            for k in 0..len + 1 {
                let ids = if k < len {
                    [2 * k, 2 * k + 1]
                } else {
                    [0, 2 * len]
                };
                let n = V::new(0.3 * m.next(), 1., 0.3 * m.next()).normalize_or_zero();
                let mut points = Vec::new();
                for _ in 0..4 {
                    let arm = V::new(m.next(), m.next(), m.next()) * (0.5 * ARM);
                    points.push((arm, 0.01 * m.next()));
                }
                let count = 1 + k % 4;
                let mut r = contact(&bodies, ids, n, &points[..count], k);
                r.swept = m.next() > 0.;
                for p in 0..count {
                    r.j[p] = m.next().abs();
                    r.t[p] = [0.1 * m.next(), 0.1 * m.next()];
                }
                rows.push(r);
            }
            let groups = vec![(0..len).collect(), vec![len]];
            let name = format!("magnitudes, {len} rows, poisoned {poison}");
            let mut case = case(name, rows, bodies, groups);
            case.poison = poison;
            cases.push(case);
        }
    }
    cases
}

/// Each member of the boundary family solves wide as its scalar rows do, at
/// every pack operation, bit for bit (LLP 1188 D3).
#[test]
fn spatial_packs_at_the_boundaries_equal_the_scalar_rows() {
    let differ: Vec<String> = family().iter().filter_map(|c| batched(c).err()).collect();
    assert!(
        differ.is_empty(),
        "{} differ:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

/// The normal block's cutoff cases straddle it: of the four rows placed an
/// ulp either side of `det > (1e-6 * aa) * bb`, the scalar row's test, the
/// first two solve the block and the last two do not.
#[test]
fn the_normal_block_cases_straddle_its_cutoff() {
    let slop = PhysicsConfig::default().slop;
    let mut met = 0;
    for case in family() {
        let Some(n) = case.name.strip_prefix("cutoff ") else {
            continue;
        };
        // Chunks alternate the friction solve's association and the block's.
        if n.parse::<usize>().unwrap() % 2 == 0 {
            continue;
        }
        let branches: Vec<bool> = (case.rows.iter())
            .map(|r| {
                let (mut r, mut rp) = (*r, RowPoints::default());
                r.prepare(&mut rp);
                r.refresh(&mut rp, &case.bodies, slop);
                tuned(&case.terms, &r, &mut rp);
                let [i, j] = [0, 1].map(|s| rp.order[s] as usize);
                let (aa, bb, cross) = (rp.points[i].kn, rp.points[j].kn, rp.coupling[0]);
                aa * bb - cross * cross > 1e-6 * aa * bb
            })
            .collect();
        assert_eq!(branches, [true, true, false, false], "{}", case.name);
        met += 1;
    }
    assert_eq!(met, 3, "block cutoff cases");
}

/// The friction limit `mu * j` and its square take the combined friction
/// coefficient, which the body magnitudes do not bound. Inside the envelope
/// (LLP 1188 D3) the coefficient is at most 2^28 and an impulse below 2^35,
/// and the square is finite. Materials of friction 2^62 on a closed contact
/// with a normal impulse of 4, unit inverse masses and no spin are past it:
/// the limit of 2^64 squares to infinity, and the pack overflows as the
/// scalar row does.
#[test]
fn the_friction_limit_squares_finitely_inside_the_envelope_and_alike_past_it() {
    let square = |mu: f32, j: f32| (mu * j) * (mu * j);
    assert!(square(2f32.powi(28), 2f32.powi(35).next_down()).is_finite());
    let mu = exact_game_physics_core::combine_friction(2f32.powi(62), 2f32.powi(62));
    assert_eq!(mu, 2f32.powi(62), "the combined coefficient");
    assert_eq!(square(mu, 4.), f32::INFINITY);
    let up = V::Y;
    let bodies = vec![
        mover(up * 1.999, V::ZERO, V::ZERO, Some([1., 1.])),
        mover(V::ZERO, V::ZERO, V::ZERO, None),
    ];
    let mut r = contact(&bodies, [1, 0], up, &[(up, -0.001)], 0);
    (r.mu, r.j[0]) = (mu, 4.);
    let name = "friction 2^62".into();
    batched(&case(name, vec![r], bodies, vec![vec![0]])).unwrap();
}

/// Row counting takes the room it is admitted: two one-point contacts in
/// gravity buckets 0 and 4095 over four bodies count their buckets only where
/// the counters fit, and take the comparison order otherwise (LLP 1188 D3).
#[test]
fn row_counting_keeps_to_its_room() {
    let mut s = SolverScratch {
        bodies: (0..4)
            .map(|_| mover(V::ZERO, V::ZERO, V::ZERO, Some([1., 1.])))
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
const SPATIAL: bool = true;

fn block_vector(v: V) -> V {
    v
}

fn block_mover(p: V, v: V, spin: V, mass: f32, inertia: [f32; 6]) -> Body {
    let mut body = mover(p, v, spin, (mass > 0.).then_some([mass, inertia[2]]));
    body.inertia = inertia;
    body
}

fn seed_impulses(row: &mut Row, old: [f32; 2]) {
    row.j[..2].copy_from_slice(&old);
}

fn solve_block(
    rows: &[Row; 4],
    bodies: &[Body],
    gaps: &[([f32; 2], [f32; 2]); 4],
    h: f32,
    relax: bool,
) -> [[[u32; 2]; 4]; 3] {
    let c = PhysicsConfig::default();
    let stored = |rows: [Row; 4]| rows.map(|r| [r.j[0], r.j[1]].map(f32::to_bits));
    let mut scalar = *rows;
    let mut points = [RowPoints::default(); 4];
    for ((row, p), &(raw, support)) in scalar.iter_mut().zip(&mut points).zip(gaps) {
        row.prepare(p);
        row.refresh(p, bodies, c.slop);
        assert_eq!([0, 1].map(|i| p.points[i].gap), raw);
        assert_eq!([0, 1].map(|i| Row::support_gap(p, i)), support);
    }
    let mut pack = Pack::default();
    let mut aux = PackAux::default();
    pack.fill(&mut aux, &scalar, &[0, 1, 2, 3], &points, bodies);
    let mut endpoints = bodies.to_vec();
    for (row, p) in scalar.iter_mut().zip(&mut points) {
        row.solve_inner(p, &mut endpoints, c, h, relax);
    }
    for (k, &(raw, support)) in gaps.iter().enumerate() {
        assert_eq!([aux.raw_gap[0].0[k], aux.raw_gap[1].0[k]], raw);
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

#[test]
fn a_gathered_box_corner_with_negative_rounded_diagonal_is_disabled() {
    use crate::fallback_tests::common::{block, body, no_gravity};
    use exact_game_collide::Collider;

    let mut sim = scene();
    sim.edit(|w| {
        no_gravity(w);
        let x = 4096f32.next_up();
        let offset = V::new(x, 3. * x, 0.) + V::new(0.5, 0.5, 0.);
        let low = body(w, 0., 0., MotionKind::DYNAMIC, block(0.5, 0.5));
        w.insert(
            low,
            Collider {
                offset,
                ..Collider::new(block(0.5, 0.5))
            },
        );
        set(
            w,
            low,
            MassProps3D {
                inv_mass: 1.,
                inv_inertia: [1., 9., 0., 3., 0., 0.],
                ..Default::default()
            },
        );
        set(
            w,
            low,
            Velocity3D {
                linear: [0., 0., 1.],
                ..Default::default()
            },
        );
        let high = body(w, offset.x, offset.y, MotionKind::STATIC, block(0.5, 0.5));
        w.insert(
            high,
            Transform(Pose {
                translation: offset + V::Z,
                ..Pose::IDENTITY
            }),
        );
    });
    sim.step(1);
    sim.edit(|w| {
        let s = &w.capability::<Physics3D>().state.2;
        assert_eq!(s.rows.len(), 1);
        assert!(s.rows[0].count >= 2);
        let row = &s.rows[0];
        let points = &s.scalar_points[0].points[..row.count];
        let i = points.iter().position(|p| p.kn < 0.).unwrap();
        let point = points[i];
        let x = 4096f32.next_up();
        assert_eq!(point.wn[0], V::Y * (1. / 256.));
        assert_eq!(point.kn, 1. - x / 256.);
        assert_eq!(row.j[i], 0.);
    });
}

use crate::fallback_tests::common;
#[path = "../architecture/packs.rs"]
mod packs;

/// The pinned pack trace's digest, how often its ticks prepared, warmed and solved
/// a pack whole, and its packs in all; `scalar` takes the row walk.
fn pack_trace(columns: usize, friction: f32, scalar: bool) -> (u64, [u64; 3], u64) {
    let (mut whole, mut all) = ([0u64; 3], 0u64);
    let digest = packs::trace(columns, friction, |tick, w| {
        let s = &mut w.capability_mut::<Physics3D>().state.2;
        if tick == 0 {
            s.scalar = scalar;
        } else if s.wide {
            assert!(!scalar, "the row walk fills no pack");
            all += s.packs.len() as u64;
            for pack in &s.packs {
                for (sum, n) in whole.iter_mut().zip(pack.whole) {
                    *sum += u64::from(n);
                }
            }
        }
    });
    (digest, whole, all)
}

/// The three-architecture pin of the pack trace reaches the complete-pack
/// preparation, warm start and solve, and the row walk gives the same digest.
#[test]
fn the_pinned_pack_trace_runs_complete_packs_and_equals_the_row_walk() {
    let pin = include_str!("../../../scripts/digests.txt")
        .lines()
        .find_map(|line| line.strip_prefix("3d-packs 0x"))
        .map(|hex| u64::from_str_radix(hex, 16).expect("the pack pin is hexadecimal"))
        .expect("the pack trace has a pin for this tier");
    let (digest, whole, all) = pack_trace(4, 0.5, false);
    println!("3d-packs {digest:#018x}: {all} packs; whole: {whole:?} prepared, warmed, solved");
    assert_eq!(digest, pin, "pack trace through lanes");
    assert!(whole.iter().all(|&n| n > 0), "no complete pack: {whole:?}");
    assert_eq!(pack_trace(4, 0.5, true), (pin, [0; 3], 0), "row walk");
    assert_eq!(packs::digest(), pin, "unwatched");
}

#[test]
fn seeded_three_columns_fill_no_complete_pack() {
    let (_, whole, all) = pack_trace(3, 0.5, false);
    assert!(all > 0 && whole == [0; 3], "{all} packs, {whole:?}");
}

#[test]
fn seeded_smooth_columns_take_the_masked_solve() {
    let (_, [prepared, warmed, solved], _) = pack_trace(4, 0., false);
    assert!(prepared > 0 && warmed > 0 && solved == 0);
}
