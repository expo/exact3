use super::*;

#[derive(Clone, Copy, Debug)]
enum Load {
    Weight,
    Force,
    Press,
}

fn mass(w: &mut World, e: Entity, value: f32) {
    // The guided column translates along its normal with no angular freedom.
    set(
        w,
        e,
        Mass {
            inv_mass: 1. / value,
            inv_inertia: Default::default(),
            ..Default::default()
        },
    );
}

#[derive(Debug, Default)]
struct Reading {
    normal: String,
    free_depth: f32,
    impacts: usize,
    clamps: u64,
    depth: f32,
    crossed: bool,
    first_crossing: Option<(usize, usize)>,
    press_crossing: Option<usize>,
    unsupported_sleep: bool,
    suspended_ticks: usize,
    first_hold: Option<(usize, usize, f32, Option<f32>)>,
    lost_slide: f32,
}

// Two consecutive ticks of zero vertical travel while clear of support
// distinguish suspension from the turning point of a free trajectory.
#[derive(Default, Clone)]
struct Airborne {
    previous_y: f32,
    stationary: bool,
}

impl Airborne {
    fn held(&mut self, y: f32, unsupported: bool) -> bool {
        let stationary = unsupported && y == self.previous_y;
        let held = stationary && self.stationary;
        self.previous_y = y;
        self.stationary = stationary;
        held
    }
}

/// A press drives a free column down. Its acceleration in excess of gravity
/// is the requested force divided by the mass below the contact being read.
fn sample(
    height: usize,
    masses: [f32; 2],
    load: Load,
    weights: f32,
    slide: f32,
    swept: bool,
    condition: Condition,
) -> Reading {
    let mut sim = scene();
    let force = 10. * weights;
    let (bodies, press) = sim.edit(|w| {
        gravity(w);
        w.resource_mut::<Limits>().max_impacts = 8192;
        if slide != 0. {
            w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
        }
        if !matches!(load, Load::Press) {
            floor(w);
        }
        let count = height + usize::from(matches!(load, Load::Weight));
        let bodies: Vec<_> = (0..count)
            .map(|i| {
                let e = body(w, 0., i as f32 + 0.5, MotionKind::DYNAMIC, block(0.5, 0.5));
                let value = if i == height {
                    weights
                } else {
                    masses.get(i).copied().unwrap_or(1.)
                };
                mass(w, e, value);
                w.insert(
                    e,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
                velocity(w, e, slide, 0.);
                select_sweep(w, e, swept);
                e
            })
            .collect();
        let press = matches!(load, Load::Press).then(|| {
            body(
                w,
                0.,
                height as f32 + 0.5,
                MotionKind::KINEMATIC,
                block(0.5, 0.5),
            )
        });
        let probe = &mut w.capability_mut::<Tier>().state.2.probe;
        probe.condition = condition;
        probe.pair = Some([bodies[0].index, bodies[1].index]);
        (bodies, press)
    });
    let dt = sim.world().resource::<PhysicsConfig>().dt;
    let top = bodies[height - 1];
    let mut read = Reading::default();
    let slop = sim.world().resource::<PhysicsConfig>().slop;
    let mut air = vec![Airborne::default(); bodies.len()];
    let ticks = std::env::var_os("PHYSICS_LOAD_TICKS").is_some();
    if ticks {
        println!("load cell {DIMENSION}D {height} {masses:?} {load:?} {weights} swept={swept} slide={slide} {condition:?}");
    }
    for tick in 1..=60 {
        if let Some(e) = press {
            let t = tick as f32 * dt;
            sim.edit(|w| {
                w.insert(
                    e,
                    KinematicTarget {
                        active: 1,
                        pose: Pose {
                            translation: Vec3::new(
                                slide * t,
                                height as f32 + 0.5 - 0.5 * (10. + force / masses[0]) * t * t,
                                0.,
                            ),
                            ..Pose::IDENTITY
                        },
                    },
                )
            });
        } else if matches!(load, Load::Force) {
            sim.edit(|w| {
                let mut f = Force::default();
                f.force[1] = -force;
                set(w, top, f);
            });
        }
        sim.step(1);
        let (hard, free_depth) = sim.edit(|w| {
            let probe = &w.capability::<Tier>().state.2.probe;
            (probe.hard, probe.free_depth)
        });
        read.normal.push(match hard {
            Some(true) => 'h',
            Some(false) => 's',
            None => '-',
        });
        read.free_depth = read.free_depth.max(free_depth);
        read.impacts += sim.world().resource::<Impacts>().as_slice().len();
        read.clamps = sim.world().resource::<SolverDiagnostics>().clamped_ccd;
        let p = |e| sim.world().require::<Transform>(e).0.translation;
        let gap = p(bodies[1]).y - p(bodies[0]).y - 1.;
        assert!(gap.is_finite());
        read.depth = read.depth.max(-gap);
        for (i, &e) in bodies.iter().enumerate() {
            let pose = p(e);
            read.lost_slide = read
                .lost_slide
                .max((slide * dt * tick as f32 - pose.x).abs());
            let support = if i > 0 {
                Some(p(bodies[i - 1]).y + 0.5)
            } else if press.is_none() {
                Some(0.)
            } else {
                None
            };
            let unsupported = support.is_none_or(|surface| pose.y - 0.5 - surface > slop + 1e-5);
            if air[i].held(pose.y, unsupported) {
                read.suspended_ticks += 1;
                read.first_hold.get_or_insert((
                    tick,
                    i,
                    pose.y,
                    support.map(|surface| pose.y - 0.5 - surface),
                ));
            }
            if let Some(surface) = support {
                if pose.y <= surface - 0.5 {
                    read.crossed = true;
                    if i > 0 {
                        read.first_crossing.get_or_insert((tick, i - 1));
                    }
                }
                read.unsupported_sleep |= pose.y - 0.5 - surface > slop + 1e-5
                    && sim.world().require::<Velocity>(e).flags == FLAG_ASLEEP;
            }
        }
        if press.is_some_and(|e| p(e).y <= p(top).y) {
            read.press_crossing.get_or_insert(tick);
        }
        if ticks {
            println!(
                "load tick {condition:?} {tick} {hard:?} {} {} {} {}",
                read.clamps, read.impacts, read.lost_slide, free_depth
            );
        }
    }
    if ticks {
        println!("load result {condition:?} {read:?}");
    }
    read
}

// The control was checked against the two independent solver publications.
fn agrees(read: &Reading, control: &Reading) -> bool {
    read.clamps == control.clamps
        && read.impacts == control.impacts
        && read.lost_slide == control.lost_slide
        && read.depth == control.depth
        && read.suspended_ticks == control.suspended_ticks
        && read.crossed == control.crossed
        && read.unsupported_sleep == control.unsupported_sleep
}

#[test]
#[ignore = "hourly: generated contact loads"]
fn overlapping_pairs_under_load() {
    let slop = PhysicsConfig::default().slop;
    let mut failures = Vec::new();
    let mut compared = 0;
    let mut press_cells = 0;
    let mut seed_refusals = 0;
    let mut held_cells = 0;
    let mut missed_slide = 0;
    let mut worst_slide = (0., None);
    let mut equal_soft = 0;
    let mut unswept_depth = 0f32;
    for height in [2, 4] {
        for masses in [
            [1., 1.],
            [1., 2.],
            [2., 1.],
            [1., 10.],
            [10., 1.],
            [1., 100.],
            [100., 1.],
        ] {
            for load in [Load::Weight, Load::Force, Load::Press] {
                for weights in [1., 10., 100.] {
                    for swept in [false, true] {
                        for slide in [0., 0.02] {
                            let cell = (DIMENSION, height, masses, load, weights, swept, slide);
                            let read = sample(
                                height,
                                masses,
                                load,
                                weights,
                                slide,
                                swept,
                                Condition::Actual,
                            );
                            let control = sample(
                                height,
                                masses,
                                load,
                                weights,
                                slide,
                                swept,
                                Condition::Differential,
                            );
                            compared += 1;
                            held_cells += usize::from(read.suspended_ticks > 0);
                            if swept && slide > 0. && read.lost_slide > 1e-4 {
                                missed_slide += 1;
                                if read.lost_slide > worst_slide.0 {
                                    worst_slide = (read.lost_slide, Some(cell));
                                }
                            }
                            equal_soft += usize::from(
                                swept
                                    && masses[0] == masses[1]
                                    && read.free_depth > slop + 1e-5
                                    && !read.normal.contains('h'),
                            );
                            if !swept {
                                unswept_depth = unswept_depth.max(read.depth);
                            }
                            if DIMENSION == 2
                                && height == 4
                                && masses == [1., 100.]
                                && matches!(load, Load::Press)
                                && weights == 10.
                                && swept
                            {
                                press_cells += 1;
                                assert_eq!(
                                    read.suspended_ticks, 0,
                                    "{cell:?}: {:?}",
                                    read.first_hold
                                );
                                println!(
                                    "press {slide}: holds {}, clamps {}, impacts {}",
                                    read.suspended_ticks, read.clamps, read.impacts
                                );
                            }
                            // One candidate differs in precisely the first swept weight cell.
                            let seeded = if height == 2
                                && masses == [1., 1.]
                                && matches!(load, Load::Weight)
                                && weights == 1.
                                && swept
                                && slide == 0.
                            {
                                Some(sample(
                                    height,
                                    masses,
                                    load,
                                    weights,
                                    slide,
                                    swept,
                                    Condition::Hard,
                                ))
                            } else {
                                None
                            };
                            seed_refusals +=
                                usize::from(!agrees(seeded.as_ref().unwrap_or(&read), &control));
                            if !agrees(&read, &control)
                                || read.normal != control.normal
                                || read.crossed
                                || read.unsupported_sleep
                                || (!swept && read.lost_slide > 1e-4)
                                || (swept && read.depth > slop + 1e-5)
                            {
                                failures.push(format!("{cell:?}: {read:?}, control {control:?}"));
                            }
                        }
                    }
                }
            }
        }
    }
    println!("{DIMENSION}D {compared} compared, {held_cells} cells with holds, {equal_soft} soft beyond threshold, {missed_slide} slide misses, worst {worst_slide:?}, unswept depth {unswept_depth}");
    assert_eq!(compared, 504);
    assert_eq!(press_cells, if DIMENSION == 2 { 2 } else { 0 });
    let expected = if DIMENSION == 2 { 0.137726 } else { 0.055755 };
    assert!((unswept_depth - expected).abs() < 1e-6);
    assert!(
        failures.is_empty(),
        "{} of {compared} cells: {}",
        failures.len(),
        failures.join("\n")
    );
    assert_eq!(seed_refusals, 1, "single-cell normal mutation");
}

#[test]
fn a_stationary_airborne_body_is_seen_before_it_sleeps() {
    let mut sim = scene();
    let e = sim.edit(|w| {
        no_gravity(w);
        body(w, 0., 1., MotionKind::DYNAMIC, block(0.5, 0.5))
    });
    let mut air = Airborne::default();
    for tick in 1..=3 {
        sim.step(1);
        let y = sim.world().require::<Transform>(e).0.translation.y;
        assert_ne!(sim.world().require::<Velocity>(e).flags, FLAG_ASLEEP);
        assert_eq!(air.held(y, y - 0.5 > 0.005), tick == 3);
    }
}

/// With translation only, equal and opposite forces of ten give a unit pair
/// ten impulse-units per second of support. The warm seed is read from the
/// actual contact map after the first tick.
#[test]
fn a_soft_pair_and_both_column_orders_measure_the_tick_of_travel() {
    let mut measurements = Vec::new();
    for order in [None, Some(false), Some(true)] {
        let mut sim = scene();
        let (lower, upper) = sim.edit(|w| {
            no_gravity(w);
            let mut make = |i: usize| {
                let e = body(
                    w,
                    0.,
                    i as f32 + 0.5,
                    if i == 0 {
                        MotionKind::STATIC
                    } else {
                        MotionKind::DYNAMIC
                    },
                    circle(0.5),
                );
                mass(w, e, 1.);
                e
            };
            let (lower, upper) = if order == Some(true) {
                let upper = make(2);
                let lower = make(1);
                make(0);
                (lower, upper)
            } else {
                if order.is_some() {
                    make(0);
                }
                (make(1), make(2))
            };
            let probe = &mut w.capability_mut::<Tier>().state.2.probe;
            probe.pair = Some([lower.index, upper.index]);
            (lower, upper)
        });
        let separation = |sim: &Sim| {
            sim.world().require::<Transform>(upper).0.translation.y
                - sim.world().require::<Transform>(lower).0.translation.y
        };
        let force = |w: &mut World| {
            for (e, y) in [
                (lower, if order.is_some() { -10. } else { 10. }),
                (upper, -10.),
            ] {
                let mut f = Force::default();
                f.force[1] = y;
                set(w, e, f);
            }
        };
        sim.edit(force);
        sim.step(1);
        let impulse: f32 = sim
            .world()
            .resource::<ImpulseMap>()
            .0
            .iter()
            .find(|(k, _)| {
                [k.low.index, k.high.index].contains(&upper.index)
                    && [k.low.index, k.high.index].contains(&lower.index)
            })
            .unwrap()
            .1
            .jn
            .iter()
            .sum();
        let c = *sim.world().resource::<PhysicsConfig>();
        let h = c.dt / c.substeps as f32;
        let decay = SoftCoeffs::compute(h, c.contact_hertz, c.contact_damping_ratio).impulse_scale;
        let predicted = h * 2. * decay * impulse;
        let start = separation(&sim);
        sim.edit(force);
        sim.step(1);
        let travel = start - separation(&sim);
        let drifts = sim.edit(|w| w.capability::<Tier>().state.2.probe.drifts.clone());
        println!(
            "order {order:?} impulse {impulse} substep prediction {predicted} measured {drifts:?} tick {travel}"
        );
        assert!((travel - drifts.iter().sum::<f32>()).abs() < 2e-6);
        if order.is_none() {
            assert!((travel - c.substeps as f32 * predicted).abs() < 2e-6);
            assert!(travel > 2. * predicted);
        }
        measurements.push(travel);
    }
    assert!((measurements[1] - measurements[2]).abs() > 1e-6);
}

#[test]
#[ignore = "hourly: load condition seeds"]
fn changed_normals_diverge_from_the_control() {
    let run = |masses, condition| sample(2, masses, Load::Weight, 1., 0., true, condition);
    let equal = run([1., 1.], Condition::Differential);
    let hard = run([1., 1.], Condition::Hard);
    assert!(hard.normal.starts_with('h') && !agrees(&hard, &equal));
    if DIMENSION == 3 {
        let unequal = run([1., 100.], Condition::Differential);
        let soft = run([1., 100.], Condition::Soft);
        assert!(
            unequal.normal.contains('h') && !soft.normal.contains('h') && !agrees(&soft, &unequal)
        );
    }
}

#[test]
fn accelerating_press_preserves_the_dynamic_order() {
    for slide in [0., 0.02] {
        let read = sample(
            4,
            [10., 1.],
            Load::Press,
            100.,
            slide,
            true,
            Condition::Actual,
        );
        println!(
            "{DIMENSION}D press slide={slide} dynamic={:?} press={:?} bottom_depth={}",
            read.first_crossing, read.press_crossing, read.depth
        );
        assert!(
            read.first_crossing.is_none() && read.press_crossing.is_none(),
            "{read:?}"
        );
    }
}
