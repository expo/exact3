//! Verification and W1 seeded refusals for LLP 1228.001 D1 (`exact-game-mesh-gen`).
use exact_game_core::math::Vec3;
use exact_game_mesh_gen::{linear_rgba, MeshBuilder};

#[test]
fn every_primitive_produces_valid_unit_normal_shape() {
    let white = linear_rgba(0.9, 0.9, 0.9, 1.0);
    let dark = linear_rgba(0.15, 0.12, 0.1, 1.0);
    let leaf_lo = linear_rgba(0.08, 0.14, 0.05, 1.0);
    let leaf_hi = linear_rgba(0.45, 0.52, 0.14, 1.0);

    let mut b = MeshBuilder::new();
    b.add_box(Vec3::new(0.0, 1.0, 0.0), Vec3::new(2.0, 1.0, 1.5), white)
        .add_oriented_box(
            Vec3::new(4.0, 1.0, 0.0),
            Vec3::splat(0.5),
            0.4,
            0.2,
            -0.1,
            white,
        )
        .add_gabled_roof(Vec3::new(0.0, 2.0, 0.0), 4.0, 3.0, 1.4, 0.25, dark)
        .add_arched_roof(Vec3::new(8.0, 2.0, 0.0), 5.0, 7.0, 2.2, 8, dark)
        .add_tapered_cylinder(
            Vec3::new(-4.0, 0.0, 0.0),
            Vec3::new(-4.0, 8.0, 0.0),
            0.18,
            0.11,
            8,
            true,
            dark,
        )
        .add_sagging_wire(
            Vec3::new(-4.0, 7.5, 0.0),
            Vec3::new(-4.0, 7.5, -25.0),
            0.85,
            0.03,
            12,
            5,
            dark,
        )
        .add_foliage_cluster(
            Vec3::new(-8.0, 5.0, -4.0),
            2.2,
            5,
            [0.8, -0.2],
            42,
            leaf_lo,
            leaf_hi,
        )
        .add_height_grid(
            [-5.0, -5.0],
            [5.0, 5.0],
            4,
            4,
            |x, z| 0.1 * (x * 0.4).sin() * (z * 0.3).cos(),
            |_, _, _| white,
        );

    let shape = b.finish().expect("all primitives must validate cleanly");
    assert!(shape.vertices.len() > 200);
    assert!(shape.indices.len() > 400);
    assert_eq!(shape.indices.len() % 3, 0);
}

#[test]
fn w1_refuses_empty_nan_zero_radius_zero_length_and_bad_segments() {
    assert!(MeshBuilder::new().finish().is_err());

    let mut nan_box = MeshBuilder::new();
    nan_box.add_box(Vec3::new(f32::NAN, 0.0, 0.0), Vec3::ONE, [255; 4]);
    assert!(nan_box.finish().is_err());

    let mut zero_cyl = MeshBuilder::new();
    zero_cyl.add_tapered_cylinder(Vec3::ZERO, Vec3::ZERO, 0.2, 0.1, 6, true, [255; 4]);
    assert!(zero_cyl.finish().is_err());

    let mut zero_rad = MeshBuilder::new();
    zero_rad.add_tapered_cylinder(Vec3::ZERO, Vec3::Y, 0.0, 0.1, 6, true, [255; 4]);
    assert!(zero_rad.finish().is_err());

    let mut bad_wire = MeshBuilder::new();
    bad_wire.add_sagging_wire(Vec3::ZERO, Vec3::X, 0.5, 0.0, 8, 4, [255; 4]);
    assert!(bad_wire.finish().is_err());

    let mut bad_grid = MeshBuilder::new();
    bad_grid.add_height_grid([5.0, 0.0], [1.0, 2.0], 2, 2, |_, _| 0.0, |_, _, _| [255; 4]);
    assert!(bad_grid.finish().is_err());
}
