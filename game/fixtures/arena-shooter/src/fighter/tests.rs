use super::*;

fn range() -> Sim {
    Sim::new::<ArenaShooter>(Mode::Range.into(), 7, IDENTITY).unwrap()
}

#[test]
fn capsule_bottom_hemisphere_meets_the_crate_edge() {
    let mut s = range();
    s.step(1);
    s.edit(|w| {
        let start = Vec3::new(-14., 1.75, 5.);
        let hit = sweep(w, start, -Vec3::Z * 2., arena::SOLID).expect("crate edge");
        let centre = w.require::<Transform>(hit.body.to_entity()).0.translation;
        assert_eq!(centre, Vec3::new(-14., 0.5, 3.));

        // Circle in the YZ plane through the crate's top front edge.
        let radius = 0.35_f64;
        let dy = (f64::from(start.y) - 0.55) - (f64::from(centre.y) + 0.5);
        let dz = (radius * radius - dy * dy).sqrt();
        let distance = f64::from(start.z) - (f64::from(centre.z) + 0.8) - dz;
        let normal = Vec3::new(0., (dy / radius) as f32, (dz / radius) as f32);
        assert!(
            (f64::from(hit.distance) - distance).abs() < 0.0002,
            "crate distance {}",
            hit.distance
        );
        assert!(
            (hit.normal - normal).length() < 0.0002,
            "crate normal {:?}",
            hit.normal
        );
    });
}

#[test]
fn capsule_upper_hemisphere_misses_a_thin_box() {
    // The top sphere is 0.28 m below the box. At x = 0.34 the near
    // corner clears the sphere. At x = 0.2 it touches before the front face.
    let radius = 0.35_f64;
    let dy = (1.85 - 0.02) - (1. + 0.55);
    let far_dx = 0.34_f64 - 0.02;
    assert!(far_dx < radius && dy < radius && far_dx.hypot(dy) > radius);
    let near_dx = 0.2 - 0.02;
    let dz = (radius * radius - near_dx * near_dx - dy * dy).sqrt();
    let distance = 1. - 0.02 - dz;
    let layer = 1 << 30;
    for (x, expected) in [(0.34, None), (0.2, Some(distance))] {
        let mut s = range();
        let body = s.edit(|w| {
            let mut shape = physics::BodyShape::new(physics::Shape::Box {
                half: Vec3::splat(0.02),
            });
            shape.layers = layer;
            physics::spawn_body(
                w,
                physics::BodyDef::new(physics::Motion::Static, at(Vec3::new(x, 1.85, 1.))),
                &[shape],
            )
            .unwrap()
        });
        s.step(1);
        s.edit(|w| {
            let hit = sweep(w, Vec3::Y, Vec3::Z * 2., layer);
            if let Some(expected) = expected {
                let hit = hit.expect("thin box touches the upper hemisphere");
                assert_eq!(hit.body.to_entity(), body);
                assert!((f64::from(hit.distance) - expected).abs() < 0.0002);
            } else {
                assert!(hit.is_none(), "thin box beside cap");
            }
        });
    }
}

#[test]
fn sweep_from_inside_the_east_wall_hits_at_zero() {
    let mut s = range();
    s.step(1);
    s.edit(|w| {
        let start = Vec3::new(22.5, 1.5, 0.);
        let hit = sweep(w, start, Vec3::X * 2., arena::SOLID).expect("sweep starts in wall");
        let centre = w.require::<Transform>(hit.body.to_entity()).0.translation;
        assert_eq!(centre, Vec3::new(22.5, 2.5, 0.));
        assert_eq!((hit.distance, hit.fraction), (0., 0.));
    });
}
