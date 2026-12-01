use super::*;

#[test]
fn capped_contact_balances_its_held_impulse_before_adding_push_out() {
    for (count, other, separation, speed, expected) in [
        (1, 0., -3.5, 0., 5.5),
        (1, 0., -10., 0., 3.5),
        (2, 8., -3.5, 0., 5.5),
        (1, 0., -3.5, 2., 2.5),
        (1, 0., -3.5, -2., 4.5),
        (1, 0., -3.5, 1., 5.),
    ] {
        let (normal, retained, _) = capped_normal(count, other, separation, speed, 4.);
        assert_eq!(
            normal, expected,
            "{count} points, separation {separation}, speed {speed}"
        );
        assert_eq!(retained, other);
    }
}

#[test]
fn impact_bias_on_either_side_of_the_resting_speed() {
    let threshold = PhysicsConfig::default().restitution_threshold;
    for (held, expected) in [(0., [1.5, 1.5]), (4., [3.5, 1.5])] {
        // Subtract the zero-gap solve at the same approach speed and impulse.
        // The remainder is the speed push-out alone added in this solve.
        let added = [threshold.next_down(), threshold.next_up()].map(|speed| {
            capped_normal(1, 0., -3.5, -speed, held).2 - capped_normal(1, 0., 0., -speed, held).2
        });
        println!("threshold {threshold} held={held} added={added:?}");
        for (observed, want) in added.into_iter().zip(expected) {
            assert!(
                (observed - want).abs() <= f32::EPSILON,
                "{observed} vs {want}"
            );
        }
    }
}
