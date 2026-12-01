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
    joint.refresh(&bodies, PhysicsConfig::default().slop, true);
    joint.solve_inner(&mut bodies, config, h, true);
    assert_eq!(bodies[1].v, V::X);
    assert_eq!(joint.j.x, 0.);
    joint.coeff = Some(SoftCoeffs::HARD);
    joint.solve_inner(&mut bodies, config, h, true);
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
        body.rot = V::X;
    }
    bodies[1].mass.inv_mass = 1.;
    bodies[1].p = V::X * separation;
    bodies[1].v = V::X * speed;
    let mut row = Row {
        ids: [0, 1],
        n: V::X,
        count,
        swept: true,
        j: V::new(held, other),
        coeff: Some(SoftCoeffs {
            bias_rate: 2.,
            mass_scale: 0.5,
            impulse_scale: 0.5,
        }),
        ..Default::default()
    };
    // The second point, where present, is open and retains its seed.
    row.anchors[1][1] = V::X * 11.;
    row.refresh(&bodies, PhysicsConfig::default().slop, true);
    row.solve_inner(&mut bodies, config, h, false);
    (row.j.x, row.j.y, bodies[1].v.x)
}

#[path = "../../../core/tests/shared/capped_normal.rs"]
mod capped;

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
    row.refresh(&bodies, PhysicsConfig::default().slop, true);
    row.solve_inner(&mut bodies, config, h, false);
    assert_eq!(row.j.x, 2f32.powi(-27), "(v_n + bias) is formed first");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_duplicate_gather_counts_both_gathers_after_one_body_is_dropped() {
    let mut scratch = SolverScratch::default();
    let body = Body::default();
    scratch.gather(&body);
    scratch.gather(&body);
    scratch.bodies.pop();
    assert_eq!(scratch.bodies.len(), 1);
    assert_eq!(
        scratch.gather_work.take().active_gathers,
        2,
        "each gather counts even when the body is dropped"
    );
}

/// A swept body pushed by a moving partner against two static supports whose
/// normals differ by about 2^-24, the lower one gathered first, so the sorted
/// rows visit them in the other order: each body's velocity and position bits
/// after one tick, through the row walk where `scalar`.
fn held_supports_scene(scalar: bool) -> Vec<u32> {
    use crate::step::retained::common::{body, circle, scene, select_sweep, velocity};
    let mut sim = scene();
    sim.edit(|w| {
        w.resource_mut::<Limits>().max_ccd_advances = 0;
        let mut c = w.resource_mut::<PhysicsConfig>();
        c.substeps = 1;
        c.contact_hertz = 12.;
        drop(c);
        let cos = exact_game_math::cos(1f32.to_radians());
        let sin = (1. - cos * cos).sqrt();
        let k = body(w, 0., 0., 2, circle(0.125));
        let m = body(w, 0.25, 0., 2, circle(0.125));
        let along = V::new(cos, -sin);
        let far = (along + V::new(sin, cos) * 2f32.powi(-24)) * 1.126;
        let low = body(w, far.x, far.y, 0, circle(1.));
        let near = body(w, 0.136 * cos, -0.136 * sin, 0, circle(0.01));
        for e in [k, m, low, near] {
            let material = Material {
                friction: 0.,
                restitution: 0.,
            };
            w.insert(e, material);
        }
        select_sweep(w, k, true);
        select_sweep(w, m, true);
        velocity(w, k, 2., 0.);
        velocity(w, m, 1., 0.);
        w.capability_mut::<Physics2D>().state.2.scalar = scalar;
    });
    sim.step(1);
    let mut bits = Vec::new();
    sim.world()
        .query::<(&Velocity2D, &Transform)>()
        .for_each(|(v, t)| {
            let p = t.0.translation;
            bits.extend([v.linear[0], v.linear[1], v.angular, p.x, p.y].map(f32::to_bits));
        });
    bits
}

/// Held supports relax over the rows in their sorted order. The bits are what
/// the solver left when it sorted the rows in place before relaxing: visiting
/// the near-parallel supports in gather order instead leaves the partner a
/// different vertical speed.
#[test]
fn held_supports_relax_in_the_sorted_row_order() {
    let sorted: [u32; 20] = [
        0xbb185847, 0xbe085fb5, 0x00000000, 0xb9379445, 0xbb115790, //
        0x00000000, 0x23c00000, 0x30d05d32, 0x3e800000, 0x00000000, //
        0x00000000, 0x00000000, 0x00000000, 0x3f901b27, 0xbca0fb65, //
        0x00000000, 0x00000000, 0x00000000, 0x3e0b3e28, 0xbb1b8cbd, //
    ];
    for scalar in [false, true] {
        assert_eq!(held_supports_scene(scalar), sorted, "row walk {scalar}");
    }
}
