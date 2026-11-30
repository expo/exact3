use super::*;

/// Two turned bodies with general inertia, the high one approaching and sliding.
fn bodies() -> [Body; 2] {
    let mut b = [Body::default(); 2];
    for (i, body) in b.iter_mut().enumerate() {
        let k = i as f32;
        body.mass.inv_mass = 0.5 + k;
        body.rigid.motion_kind = 2;
        body.rot = Quat::from_axis_angle(V::new(1., 2., 3.).normalize_or_zero(), 0.3 + k);
        body.inertia = world_inv_inertia(body.rot, [2., 3., 4., 0.5, 0.25, -0.5]);
        body.v = V::new(0.3 - 0.6 * k, -k, 0.1);
        body.spin = V::new(0.2, -0.4 + k, 0.5 * k);
    }
    b
}
/// A contact row whose points overlap by 0.01 along +Y at general arms.
fn contact(b: &[Body; 2], count: usize, mu: f32) -> (Row, RowPoints) {
    let (t, u) = tangent_basis_3d(V::Y);
    let mut r = Row {
        ids: [0, 1],
        n: V::Y,
        mu,
        count,
        basis: [t, u],
        coeff: Some(SoftCoeffs::HARD),
        ..Default::default()
    };
    for k in 0..count {
        let arm = V::new(0.5 - k as f32, 0.4, 0.3 * k as f32 - 0.2);
        r.anchors[0][k] = unrotate(b[0].rot, arm);
        r.anchors[1][k] = unrotate(b[1].rot, arm - V::Y * 0.01);
    }
    let mut rp = RowPoints::default();
    r.prepare(&mut rp);
    r.refresh(&mut rp, b, PhysicsConfig::default().slop);
    (r, rp)
}
/// The largest relative velocity left along `d` at the row's points after one pass,
/// measured with the arms and full inertia rather than the held terms.
fn residual(mut b: [Body; 2], (r, rp): &mut (Row, RowPoints), tangential: bool) -> f32 {
    r.solve_inner(rp, &mut b, PhysicsConfig::default(), 1. / 240., true);
    let [t, u] = r.basis;
    (0..r.count)
        .flat_map(|i| {
            let v = relative(&b[0], &b[1], rp.points[i].arms);
            if tangential {
                vec![v.dot(t), v.dot(u)]
            } else {
                vec![v.dot(r.n)]
            }
        })
        .fold(0., |m, v| v.abs().max(m))
}
#[test]
fn a_pass_on_held_terms_stops_a_normal_block_and_a_frictional_point() {
    let b = bodies();
    assert!(residual(b, &mut contact(&b, 2, 0.), false) < 1e-5);
    assert!(residual(b, &mut contact(&b, 1, 10.), true) < 1e-5);
}
#[test]
fn seeded_inconsistent_held_terms_leave_relative_velocity() {
    let b = bodies();
    let mut r = contact(&b, 2, 0.);
    let n = r.0.n;
    r.1.points[0].wn = r.1.points[0].arms.map(|arm| arm.cross(n));
    assert!(
        residual(b, &mut r, false) > 1e-2,
        "response without inertia"
    );
    let mut r = contact(&b, 2, 0.);
    r.1.coupling[0] = -r.1.coupling[0];
    assert!(residual(b, &mut r, false) > 1e-2, "block coupling sign");
    let mut r = contact(&b, 1, 10.);
    r.1.points[0].wt.swap(0, 1);
    assert!(
        residual(b, &mut r, true) > 1e-2,
        "tangent responses swapped"
    );
}
/// Blocks whose determinant's reciprocal is not finite: diagonals of 1e-20 and no
/// coupling, at relative speeds of the same order. The divisions take the numerator
/// first (D2), so each impulse is finite.
#[test]
fn blocks_with_tiny_diagonals_solve_to_finite_impulses() {
    let b = bodies().map(|mut b| {
        b.v *= 1e-20;
        b.spin *= 1e-20;
        b
    });
    for (count, mu) in [(2, 0.), (1, 10.)] {
        let (mut r, mut rp) = contact(&b, count, mu);
        for p in &mut rp.points[..count] {
            p.kn = 1e-20;
            p.kt = [1e-20, 0., 1e-20];
        }
        rp.coupling[0] = 0.;
        let mut bodies = b;
        r.solve_inner(
            &mut rp,
            &mut bodies,
            PhysicsConfig::default(),
            1. / 240.,
            true,
        );
        let finite = |x: f32| x.is_finite();
        assert!(r.j[..count].iter().all(|&j| finite(j)), "{:?}", r.j);
        assert!(
            r.t[..count].iter().flatten().all(|&t| finite(t)),
            "{:?}",
            r.t
        );
    }
}
/// A box with unequal principal inertias spinning fast on a floor, so its arms turn
/// across every substep while its rows hold the tick-start terms: the digest after 30
/// ticks, of the running world and of its save at tick 10 loaded, and whether every
/// pose stayed finite.
#[test]
fn a_spinning_anisotropic_box_on_held_terms_stays_finite_and_continues() {
    use crate::fallback_tests::common::*;
    let mut sim = scene();
    let e = sim.edit(|w| {
        floor(w);
        let e = body(w, 0., 0.45, 2, block(0.8, 0.5));
        set(
            w,
            e,
            MassProps3D {
                inv_mass: 1.,
                inv_inertia: [2., 6., 12., 0.5, 0., -0.25],
                ..Default::default()
            },
        );
        set(
            w,
            e,
            Velocity3D {
                angular: [3., 20., -2.],
                ..Default::default()
            },
        );
        e
    });
    sim.step(10);
    let save = sim.save();
    sim.step(20);
    let pose = sim.world().require::<Transform>(e).0;
    let finite = [pose.translation.x, pose.translation.y, pose.translation.z]
        .into_iter()
        .chain([
            pose.rotation.x,
            pose.rotation.y,
            pose.rotation.z,
            pose.rotation.w,
        ])
        .all(f32::is_finite);
    assert!(finite, "{pose:?}");
    assert!(
        pose.translation.y > 0.,
        "the box stays on the floor: {pose:?}"
    );
    let mut loaded = Sim::load::<Scene>(&save).unwrap();
    loaded.step(20);
    assert_eq!(loaded.hash(), sim.hash());
}
