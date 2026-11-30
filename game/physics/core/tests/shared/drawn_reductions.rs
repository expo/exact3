// The drawn generator's reduced scenes as a family of the sweep, included
// in `sweep_families.rs` so the replay names it with the others.

/// Scenes reduced from the drawn generator (LLP 1188 D4). Cases 0 and 1: a
/// frictionless ball at a coarse coordinate meets a turned box and keeps
/// its spin, D2's arm `R * (a - c)` passing through its centre. Cases 2
/// and 3, planar: a thin plate falling onto a chain at 1.35 and at
/// 1,310,720 units a second stops at its front.
#[test]
#[ignore = "run by the sweep replay"]
fn drawn_reductions() {
    for i in (0..4).filter(|i| crate::capture::selected(*i)) {
        let far = 524288.;
        if i < 2 {
            let spin = [0., 30.][i];
            let mut box_ = object(
                cuboid(0.25, 0.125, 0.25),
                Vec3::new(far + 0.40077415, far, 0.),
            );
            box_.pose.rotation = angle(0.3);
            let mut ball = object(circle(0.125), Vec3::new(far, far, 0.));
            ball.mobile = true;
            ball.velocity = Vec3::X * 2621440.;
            ball.spin = Vec3::Z * spin;
            let case = Case {
                ticks: 2,
                ..pair(box_, ball)
            };
            for div in divisions() {
                simulate_observed(i, case, div, |sim, e, tick| {
                    let kept = spin_value(&sim.world().require::<Velocity>(e));
                    assert_eq!(kept, spin, "case {i} tick {tick}");
                })
                .unwrap_or_else(|e| panic!("case {i}: {e:?}"));
            }
            continue;
        }
        if PLANAR {
            let (height, speed) = [(0.021, 1.35), (1.251, 1310720.)][i - 2];
            plate_on_a_chain(i, height, speed);
        }
    }
}

/// A thin plate falling onto a chain stops at its front: a chain has no
/// interior and admits no penetration.
fn plate_on_a_chain(i: usize, height: f32, speed: f32) {
    let mut plate = object(cuboid(0.5, 0.001, 0.5), Vec3::Y * height);
    plate.mobile = true;
    plate.velocity = Vec3::Y * -speed;
    let mut case = pair(object(cuboid(2., 0.25, 2.), Vec3::ZERO), plate);
    case.surface = Surface::Chain { width: 2. };
    for div in divisions() {
        simulate_observed(i, case, div, |sim, e, tick| {
            let bottom = sim.world().require::<Transform>(e).0.translation.y - 0.001;
            assert!(bottom >= -1e-5, "case {i} tick {tick}: {bottom}");
        })
        .unwrap_or_else(|e| panic!("case {i}: {e:?}"));
    }
}
