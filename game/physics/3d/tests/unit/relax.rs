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

fn capped_normal(
    count: usize,
    other: f32,
    separation: f32,
    speed: f32,
    held: f32,
) -> (f32, f32, f32) {
    let config = PhysicsConfig::default();
    let h = config.dt / config.substeps as f32;
    let mut bodies = [Body::default(); 2];
    for body in &mut bodies {
        body.rot = exact_game_math::Quat::IDENTITY;
    }
    bodies[1].mass.inv_mass = 1.;
    bodies[1].rigid.motion_kind = 2;
    bodies[1].p = V::X * separation;
    bodies[1].v = V::X * speed;
    let mut row = Row {
        ids: [0, 1],
        n: V::X,
        count,
        swept: true,
        j: [held, other, 0., 0.],
        coeff: Some(SoftCoeffs {
            bias_rate: 2.,
            mass_scale: 0.5,
            impulse_scale: 0.5,
        }),
        ..Default::default()
    };
    // The second point, where present, is open and retains its seed.
    row.anchors[1][1] = V::X * 11.;
    let mut rp = RowPoints::default();
    row.prepare(&mut rp);
    row.refresh(&mut rp, &bodies, PhysicsConfig::default().slop);
    row.solve_inner(&mut rp, &mut bodies, config, h, false);
    (row.j[0], row.j[1], bodies[1].v.x)
}

#[path = "../../../core/tests/shared/capped_normal.rs"]
mod capped;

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
