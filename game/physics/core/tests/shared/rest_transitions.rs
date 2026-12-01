use super::*;

struct Release {
    speeds: [f32; 10],
    highest_gap: f32,
    column_gap: f32,
}

#[derive(Clone, Copy, Debug)]
enum Remove {
    LoadAboveFloor,
    Top,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Control {
    Retain,
    ClearNormals,
    Launch,
}

fn after_deletion(count: usize, remove: Remove, control: Control) -> Release {
    let mut sim = scene();
    let (floor, bodies) = sim.edit(|w| {
        let (floor, boxes) = stack(w, 1, count, false);
        column_load(w, boxes[count - 1], 100., 9.);
        // Delete at the ordinary sleep boundary with the last solve still live.
        w.resource_mut::<PhysicsConfig>().quiet_ticks = u16::MAX.into();
        (floor, boxes)
    });
    let index = match remove {
        Remove::LoadAboveFloor => 0,
        Remove::Top => count - 2,
    };
    let (light, load) = (bodies[index], bodies[index + 1]);
    let support = if index == 0 { floor } else { bodies[index - 1] };
    let quiet = (1..=1200).any(|_| {
        sim.step(1);
        bodies.iter().all(|&e| {
            sim.world().require::<Velocity>(e).quiet_ticks
                >= PhysicsConfig::default().quiet_ticks as u16
        })
    });
    assert!(quiet, "the load must first come to rest");
    let impulse = |a: Entity, b: Entity| -> f32 {
        sim.world()
            .resource::<ImpulseMap>()
            .0
            .iter()
            .filter(|(k, _)| {
                [k.low.index, k.high.index].contains(&a.index)
                    && [k.low.index, k.high.index].contains(&b.index)
            })
            .flat_map(|(_, p)| p.jn)
            .sum()
    };
    assert!(impulse(support, light) > 3. && impulse(light, load) > 3.);
    let height = |s: &Sim, e| s.world().require::<Transform>(e).0.translation.y;
    assert!(height(&sim, load) > height(&sim, light));
    sim.edit(|w| {
        for &e in &bodies[index + 1..] {
            assert!(w.despawn(e));
        }
        if control == Control::ClearNormals {
            let mut rows = w.resource_mut::<ImpulseMap>();
            let entries = rows
                .0
                .iter()
                .map(|(&key, &row)| (key, row))
                .collect::<Vec<_>>();
            for (key, mut row) in entries {
                row.jn.fill(0.);
                rows.0.insert(key, row);
            }
        }
        if control == Control::Launch {
            velocity(w, light, 0., 6.);
        }
    });
    let mut highest_gap = f32::NEG_INFINITY;
    let mut column_gap = f32::NEG_INFINITY;
    let speeds = std::array::from_fn(|_| {
        sim.step(1);
        let mut surface = height(&sim, floor) + 0.5;
        for &e in &bodies[..=index] {
            let pose = sim.world().require::<Transform>(e).0;
            let half = box_extent(pose, Vec3::Y);
            let gap = pose.translation.y - half - surface;
            column_gap = column_gap.max(gap);
            if e == light {
                highest_gap = highest_gap.max(gap);
            }
            surface = pose.translation.y + half;
        }
        speeds(&sim.world().require::<Velocity>(light)).0
    });
    println!(
        "{DIMENSION}D unloaded {count} boxes {remove:?} {control:?} speeds={speeds:?} highest gap={highest_gap} column gap={column_gap}"
    );
    Release {
        speeds,
        highest_gap,
        column_gap,
    }
}

fn held_on_the_floor(r: &Release) -> bool {
    let config = PhysicsConfig::default();
    r.highest_gap <= config.slop && r.speeds.iter().all(|&v| v <= config.linear_sleep_speed)
}

#[test]
fn removing_a_settled_load_bounds_the_next_ten_speeds() {
    for count in [2, 10] {
        assert!(held_on_the_floor(&after_deletion(
            count,
            Remove::LoadAboveFloor,
            Control::Retain
        )));
    }
    assert!(!held_on_the_floor(&after_deletion(
        2,
        Remove::LoadAboveFloor,
        Control::Launch
    )));
}

#[test]
#[ignore = "the compressed column rebounds when its load leaves"]
fn removing_the_load_from_a_compressed_column() {
    let (warm, cold) = if DIMENSION == 2 {
        ((5.11871, 0.051025), (4.97353, 0.045304))
    } else {
        ((3.48727, 0.046492), (3.33490, 0.042131))
    };
    for (control, (speed, gap)) in [(Control::Retain, warm), (Control::ClearNormals, cold)] {
        let released = after_deletion(10, Remove::Top, control);
        let peak = released.speeds.into_iter().fold(0., f32::max);
        assert!((peak - speed).abs() <= 1e-5, "awaited rebound speed {peak}");
        assert!(
            (released.column_gap - gap).abs() <= 1e-6,
            "awaited column gap {}",
            released.column_gap
        );
    }
}

#[test]
fn a_fresh_impact_at_the_resting_threshold_has_no_held_lift() {
    let threshold = PhysicsConfig::default().restitution_threshold;
    for speed in [threshold.next_down(), threshold.next_up()] {
        let response = |height| {
            let mut sim = scene();
            let ball = sim.edit(|w| {
                no_gravity(w);
                let mut config = w.resource_mut::<PhysicsConfig>();
                config.substeps = 1;
                config.contact_hertz = 12.;
                config.relaxation_iterations = 0;
                drop(config);
                floor(w);
                let ball = body(w, 0., height, MotionKind::DYNAMIC, circle(0.5));
                velocity(w, ball, 0., -speed);
                ball
            });
            sim.step(1);
            let outgoing = sim.world().require::<Velocity>(ball).linear[1];
            outgoing
        };
        let added = response(0.30) - response(0.50);
        let config = PhysicsConfig::default();
        let mass_scale =
            SoftCoeffs::compute(config.dt, 12., config.contact_damping_ratio).mass_scale;
        println!("{DIMENSION}D new impact speed={speed:?} push-out={added}");
        // Above the threshold the inelastic bounce removes the zero-gap
        // control's residual closing speed. The deep contact already opens.
        let correction = if speed > threshold {
            (1. - mass_scale) * speed
        } else {
            0.
        };
        let expected = mass_scale * config.max_push_out_speed - correction;
        assert!((added - expected).abs() <= 2. * f32::EPSILON);
    }
}

// A moving crown strikes an unloaded, stationary column. With gravity off
// its incoming kinetic energy is the whole external energy budget.
#[test]
fn the_raised_resting_threshold_bounds_a_struck_column() {
    let mut sim = scene();
    let bodies = sim.edit(|w| {
        let (_, bodies) = stack(w, 1, 3, false);
        column_load(w, bodies[2], 10., 0.);
        let mut c = w.resource_mut::<PhysicsConfig>();
        c.restitution_threshold = 10.;
        c.substeps = 1;
        c.contact_hertz = 12.;
        bodies
    });
    sim.step(127);
    assert!(bodies.iter().all(|&e| kinetic(sim.world(), e) == 0.));
    sim.edit(|w| velocity(w, bodies[2], 0., -8.));
    let energy = |s: &Sim| -> f64 {
        bodies
            .iter()
            .map(|&e| {
                f64::from(kinetic(s.world(), e)) / f64::from(s.world().require::<Mass>(e).inv_mass)
            })
            .sum()
    };
    let incoming = energy(&sim);
    let mut peak_energy = 0f64;
    let mut peak_separating = 0f32;
    for _ in 128..=300 {
        sim.step(1);
        let mut below = 0.;
        for &e in &bodies {
            let up = sim.world().require::<Velocity>(e).linear[1];
            peak_separating = peak_separating.max(up - below);
            below = up;
        }
        let current = energy(&sim);
        assert!(current.is_finite());
        peak_energy = peak_energy.max(current);
    }
    println!("{DIMENSION}D threshold=10 struck column peak separating={peak_separating:.9} peak KE={peak_energy:.9} incoming={incoming:.9}");
    assert!(peak_energy <= incoming);
    // Limiting only the lift to speed one changes this response even with
    // restitution still suppressed below ten.
    let expected = if DIMENSION == 2 { 1.941228 } else { 3.277355 };
    assert!((peak_separating - expected).abs() <= 1e-5);
}
