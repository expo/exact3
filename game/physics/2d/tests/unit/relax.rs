use super::*;

#[test]
fn seeded_hard_relaxation_changes_soft_joint_velocity() {
    let config = PhysicsConfig::default();
    let h = config.dt / config.substeps as f32;
    let mut bodies = [Body::default(); 2];
    bodies[1].mass.inv_mass = 1.;
    bodies[1].v = V::X;
    let mut joint = Row {
        joint: Some(EntityKey::default().to_entity()),
        ids: [0, 1],
        n: V::X,
        count: 1,
        coeff: Some(SoftCoeffs::compute(h, 4., 1.)),
        ..Default::default()
    };
    joint.refresh(&bodies);
    joint.solve::<true>(&mut bodies, config, h);
    assert_eq!(bodies[1].v, V::X);
    assert_eq!(joint.j.x, 0.);
    joint.coeff = Some(SoftCoeffs::HARD);
    joint.solve::<true>(&mut bodies, config, h);
    assert_eq!(bodies[1].v, V::ZERO);
    assert_eq!(joint.j.x, -1.);
}

#[test]
fn block_normals_satisfy_all_four_active_sets() {
    let k = Axis {
        diag: V::new(2., 3.),
        off: -1.,
        ..Default::default()
    };
    for expected in [V::new(1., 2.), V::X, V::Y, V::ZERO] {
        let slack = V::new(f32::from(expected.x == 0.), f32::from(expected.y == 0.));
        let rhs = k.product(expected) - slack;
        let impulse = k.normal(rhs, V::ONE, [true; 2], false);
        let residual = k.product(impulse) - rhs;
        assert_eq!(impulse, expected);
        assert!(residual.x >= 0. && residual.y >= 0.);
        assert_eq!(impulse * residual, V::ZERO);
    }
    let singular = Axis {
        diag: V::ONE,
        off: 1.,
        ..Default::default()
    };
    let impulse = singular.normal(V::ONE, V::ZERO, [true; 2], false);
    assert_eq!(singular.product(impulse), V::ONE);
}

#[test]
fn capped_soft_contact_still_decays_a_warm_seed() {
    let config = PhysicsConfig::default();
    let h = config.dt / config.substeps as f32;
    let mut bodies = [Body::default(); 2];
    bodies[1].mass.inv_mass = 1.;
    bodies[1].p = V::X * -10.;
    let mut row = Row {
        ids: [0, 1],
        n: V::X,
        count: 1,
        j: V::new(4., 0.),
        coeff: Some(SoftCoeffs {
            bias_rate: 2.,
            mass_scale: 0.5,
            impulse_scale: 0.5,
        }),
        ..Default::default()
    };
    row.refresh(&bodies);
    row.solve::<false>(&mut bodies, config, h);
    assert_eq!(row.j.x, 3.5, "bias cap still subtracts seed decay");
}

#[test]
fn scalar_contact_update_cancels_velocity_and_bias_before_the_seed() {
    let config = PhysicsConfig::default();
    let h = config.dt / config.substeps as f32;
    let mut bodies = [Body::default(); 2];
    bodies[1].mass.inv_mass = 1.;
    bodies[1].p = V::X * -10.;
    bodies[1].v = V::X * 3.;
    let seed = 2f32.powi(-26);
    let mut row = Row {
        ids: [0, 1],
        n: V::X,
        count: 1,
        j: V::new(seed, 0.),
        coeff: Some(SoftCoeffs {
            bias_rate: 2.,
            mass_scale: 0.5,
            impulse_scale: 0.5,
        }),
        ..Default::default()
    };
    row.refresh(&bodies);
    row.solve::<false>(&mut bodies, config, h);
    assert_eq!(row.j.x, 2f32.powi(-27), "(v_n + bias) is formed first");
}
