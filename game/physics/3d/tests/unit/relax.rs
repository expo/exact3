use super::*;

#[test]
fn seeded_hard_relaxation_changes_soft_joint_velocity() {
    let config = PhysicsConfig::default();
    let h = config.dt / config.substeps as f32;
    let mut bodies = [Body::default(); 2];
    bodies[1].mass.inv_mass = 1.;
    bodies[1].rigid.motion_kind = 2;
    bodies[1].v = V::X;
    let mut joint = Row {
        joint: Some(EntityKey::default().to_entity()),
        ids: [0, 1],
        n: V::X,
        count: 1,
        coeff: Some(SoftCoeffs::compute(h, 4., 1.)),
        ..Default::default()
    };
    let mut rp = RowPoints::default();
    joint.prepare(&mut rp);
    joint.refresh(&mut rp, &bodies, PhysicsConfig::default().slop);
    joint.solve_inner(&mut rp, &mut bodies, config, h, true);
    assert_eq!(bodies[1].v, V::X);
    assert_eq!(joint.j[0], 0.);
    joint.coeff = Some(SoftCoeffs::HARD);
    joint.solve_inner(&mut rp, &mut bodies, config, h, true);
    assert_eq!(bodies[1].v, V::ZERO);
    assert_eq!(joint.j[0], -1.);
}

#[test]
fn capped_soft_contact_still_decays_a_warm_seed() {
    let config = PhysicsConfig::default();
    let h = config.dt / config.substeps as f32;
    let mut bodies = [Body::default(); 2];
    bodies[1].mass.inv_mass = 1.;
    bodies[1].rigid.motion_kind = 2;
    bodies[1].p = V::X * -10.;
    let mut row = Row {
        ids: [0, 1],
        n: V::X,
        count: 1,
        j: [4., 0., 0., 0.],
        coeff: Some(SoftCoeffs {
            bias_rate: 2.,
            mass_scale: 0.5,
            impulse_scale: 0.5,
        }),
        ..Default::default()
    };
    let mut rp = RowPoints::default();
    row.prepare(&mut rp);
    row.refresh(&mut rp, &bodies, PhysicsConfig::default().slop);
    row.solve_inner(&mut rp, &mut bodies, config, h, false);
    assert_eq!(row.j[0], 3.5, "bias cap still subtracts seed decay");
}

#[test]
fn scalar_contact_update_cancels_velocity_and_bias_before_the_seed() {
    let config = PhysicsConfig::default();
    let h = config.dt / config.substeps as f32;
    let mut bodies = [Body::default(); 2];
    bodies[1].mass.inv_mass = 1.;
    bodies[1].rigid.motion_kind = 2;
    bodies[1].p = V::X * -10.;
    bodies[1].v = V::X * 3.;
    let seed = 2f32.powi(-26);
    let mut row = Row {
        ids: [0, 1],
        n: V::X,
        count: 1,
        j: [seed, 0., 0., 0.],
        coeff: Some(SoftCoeffs {
            bias_rate: 2.,
            mass_scale: 0.5,
            impulse_scale: 0.5,
        }),
        ..Default::default()
    };
    let mut rp = RowPoints::default();
    row.prepare(&mut rp);
    row.refresh(&mut rp, &bodies, PhysicsConfig::default().slop);
    row.solve_inner(&mut rp, &mut bodies, config, h, false);
    assert_eq!(row.j[0], 2f32.powi(-27), "(v_n + bias) is formed first");
}
