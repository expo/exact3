use super::super::*;
use super::clamp::{clamp_velocity, nearest, Plane};
use super::{can_recheck, grant, release_cluster, straight_advance, Support};

#[test]
fn exhausted_partial_certificates_make_counted_progress() {
    assert!(!can_recheck(0., 0.5, 0.53125));
    assert!(can_recheck(0., 0.5, 0.5625));
    assert!(can_recheck(0., 0., f32::from_bits(1)));
    assert!(!can_recheck(0.5, 0.5, 0.5));
}

#[test]
fn clamp_law_released_end_keeps_the_incident_earlier_plane() {
    let mut flights = [Flight::default(); 2];
    flights[0].clamped = true;
    flights[1].planes[0] = (V::Y, 0);
    flights[1].plane_count = 1;
    release_cluster(&mut flights, 0, 0.125);
    assert_eq!(flights[0].at, 0.125);
    assert_eq!(&flights[0].planes[..flights[0].plane_count], &[(-V::Y, 1)]);
}

#[test]
fn an_inner_advance_cannot_round_past_its_last_safe_clock() {
    let (clock, elapsed, end) = (
        f32::from_bits(0x3100004d),
        f32::from_bits(0x31818e8e),
        f32::from_bits(0x31c18eb5),
    );
    assert!(clock + (elapsed + (end - (clock + elapsed))) > end);
    assert!(clock + (elapsed + grant(clock, elapsed, end)) <= end);
}

#[test]
// 524288.375 is exact in binary32: the lint counts its decimal digits.
#[allow(clippy::excessive_precision)]
fn coincident_grid_jumps_and_a_terminal_snap_have_separate_clocks() {
    let bodies = [524288., 524288.375].map(|x| {
        let mut b = Body {
            pose: Pose {
                translation: Vec3::X * x,
                ..Pose::IDENTITY
            },
            ..Body::default()
        };
        b.sync();
        b
    });
    let f = Flight::default();
    let roots = bodies
        .each_ref()
        .map(|b| (b, &f, V::X * 0.125, b.origin(), None));
    assert_eq!(
        straight_advance(roots, V::X, (0.005, 0.), (0., 0., 1.)),
        f32::INFINITY
    );
    assert_eq!(
        straight_advance(roots, V::X, (0.005, 0.0625), (0., 0., 1.)),
        1.0f32.next_down()
    );
}

#[test]
fn first_rounded_centre_placement_is_inside_the_straight_bound() {
    let mut moving = Body {
        pose: Pose {
            translation: Vec3::X * 1.875,
            ..Pose::IDENTITY
        },
        ..Body::default()
    };
    moving.mass.local_centre[0] = 4_194_304.;
    moving.sync();
    let mut fixed = Body {
        pose: Pose::IDENTITY,
        ..Body::default()
    };
    fixed.sync();
    let f = Flight::default();
    let roots = [
        (&moving, &f, V::ZERO, moving.origin(), None),
        (&fixed, &f, V::ZERO, fixed.origin(), None),
    ];
    let time = straight_advance(roots, V::X, (0.0625, 0.), (0., 0., 1.));
    let start = moving.origin();
    moving.drift(1.).unwrap();
    assert!(moving.origin().x - start.x > 0.0625);
    assert_eq!(time, 0.);
}

#[test]
fn a_column_shares_the_floor_impulse_across_its_active_planes() {
    let mut bodies = vec![Body::default(); 33];
    let mut flight = vec![Flight::default(); bodies.len()];
    for k in 1..bodies.len() {
        bodies[k].rigid.motion_kind = MotionKind::DYNAMIC;
        bodies[k].mass.inv_mass = 1. / k as f32;
        bodies[k].v = V::X * k as f32 - V::Y;
        if k > 1 {
            flight[k].planes[0] = (-V::Y, k - 1);
            flight[k].plane_count = 1;
        }
        if k + 1 < bodies.len() {
            let slot = flight[k].plane_count;
            flight[k].planes[slot] = (V::Y, k + 1);
            flight[k].plane_count += 1;
        }
    }
    let mut rest = vec![];
    let pair = clamp_velocity(&bodies, &flight, [0, 1], V::Y, &mut rest).unwrap();
    assert_eq!(rest.len(), bodies.len() - 2);
    for (id, v) in rest.into_iter().chain([(1, pair[1])]) {
        assert!((v - V::X * id as f32).length() < 1e-6);
    }
}

#[test]
fn clamp_law_accepts_the_full_range_of_positive_inverse_masses() {
    for inverse in [f32::MAX, f32::from_bits(1)] {
        let mut bodies = [Body::default(); 2];
        for (b, v) in bodies.iter_mut().zip([V::X, -V::X]) {
            b.rigid.motion_kind = MotionKind::DYNAMIC;
            b.mass.inv_mass = inverse;
            b.v = v + V::Y;
        }
        let answer = clamp_velocity(&bodies, &[Flight::default(); 2], [0, 1], V::X, &mut vec![]);
        assert!(answer
            .unwrap()
            .into_iter()
            .all(|v| (v - V::Y).length() < 1e-6));
    }
}

#[test]
fn clamp_law_tangential_speed_does_not_hide_a_closing_rate() {
    let mut bodies = [Body::default(); 2];
    for (body, sign) in bodies.iter_mut().zip([1., -1.]) {
        body.rigid.motion_kind = MotionKind::DYNAMIC;
        body.mass.inv_mass = 1.;
        body.v = (V::X * f32::MAX + V::Y) * sign;
    }
    let got = clamp_velocity(&bodies, &[Flight::default(); 2], [0, 1], V::Y, &mut vec![]).unwrap();
    for (v, body) in got.into_iter().zip(bodies) {
        assert_eq!(v.x, body.v.x);
        assert!(v.y.abs() < 1e-6);
    }
}

#[test]
fn clamp_law_dependent_planes_at_speed() {
    let n = V::X * 0.6 + V::Y * 0.8;
    for speed in [1., 18., 1048576.] {
        for ulps in -16..=16 {
            let mut bodies = [Body::default(); 4];
            bodies[0].rigid.motion_kind = MotionKind::DYNAMIC;
            bodies[0].mass.inv_mass = 1.;
            bodies[0].v = -V::X * speed
                + V::Y * f32::from_bits((f32::to_bits(speed * 0.75) as i32 + ulps) as u32);
            let mut flights = [Flight::default(); 4];
            flights[0].planes[..2].copy_from_slice(&[(n, 1), (-n, 2)]);
            flights[0].plane_count = 2;
            let pair = clamp_velocity(&bodies, &flights, [0, 3], -n, &mut vec![])
                .unwrap_or_else(|| panic!("speed {speed}, ulps {ulps}"));
            assert!((pair[0] - bodies[0].v).length() < speed * 3e-5);
        }
    }
}

#[test]
fn clamp_law_a_carried_partner_supplies_its_rate() {
    let mut bodies = [Body::default(); 4];
    let mut flights = [Flight::default(); 4];
    for i in [0, 1] {
        bodies[i].rigid.motion_kind = MotionKind::DYNAMIC;
        bodies[i].mass.inv_mass = 1.;
    }
    bodies[0].v = V::X - V::Y;
    bodies[1].v = -V::X;
    bodies[2].prescribed_linear = -V::X;
    flights[0].planes[0] = (V::X, 1);
    flights[0].plane_count = 1;
    flights[1].clamped = true;
    flights[1].carrier = Some((
        2,
        wide::Anchor::new(Pose::IDENTITY, Pose::IDENTITY, 0., true, true),
    ));
    let answer = clamp_velocity(&bodies, &flights, [0, 3], -V::Y, &mut vec![]).unwrap();
    assert_eq!(answer[0], -V::X);
}

#[test]
fn clamp_law_tighter_dependent_plane_releases_the_old_multiplier() {
    let axis = wide_vector(V::Y);
    let origin = [axis * 3., axis * 2., axis];
    let planes = [1, 2].map(|i| Plane {
        ends: [0, i],
        normal: axis,
    });
    let out = nearest(&origin, &planes, &[1., 0., 0.]).unwrap();
    assert_eq!(out[0], axis);
}

#[test]
fn clamp_law_large_loaded_pile_with_one_hold() {
    const COUNT: usize = 64;
    let mut bodies = vec![Body::default(); COUNT];
    let mut rows = Vec::new();
    for (i, body) in bodies.iter_mut().enumerate() {
        if i == 0 {
            continue;
        }
        body.rigid.motion_kind = MotionKind::DYNAMIC;
        body.mass.inv_mass = 1.;
        body.v = V::X - V::Y * i as f32;
        rows.push(Row {
            ids: [i - 1, i],
            n: V::Y,
            swept: true,
            count: 1,
            ..Default::default()
        });
    }
    let mut drift = Drift::default();
    drift
        .sweeps
        .push((rows[0].key, [0, 1], 0., V::Y, Support::Manifold));
    drift.flight.resize(COUNT, Flight::default());
    drift.flight[1].clamped = true;
    drift.flight[1].projected = true;
    let residual = |b: &[Body]| {
        b[1..]
            .iter()
            .map(|body| (body.v - V::X).length())
            .fold(0., f32::max)
    };
    // Omitting the loaded relaxation leaves every upper contact closing.
    assert_eq!(residual(&bodies), (COUNT - 1) as f32);
    let clock = std::time::Instant::now();
    drift.relax_held_supports(&mut bodies, &rows, |k| k, |_| true);
    println!(
        "{COUNT} bodies, {} loaded rows, one hold: {:?}",
        rows.len(),
        clock.elapsed()
    );
    assert!(residual(&bodies) < 1e-5);
}
