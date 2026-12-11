//! Verification and W1 seeded refusals for LLP 1228.001 D1 and LLP 1233.000 D4.1 (`exact-game-mesh-gen`).
use exact_game_3d::{Shape, Vertex};
use exact_game_core::math::{sin_cos, Quat, Vec3};
use exact_game_mesh_gen::{linear_rgba, MeshBuilder};

fn fnv1a_shape(shape: &Shape) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(&(shape.vertices.len() as u64).to_le_bytes());
    mix(&(shape.indices.len() as u64).to_le_bytes());
    for v in &shape.vertices {
        for f in [
            v.position.x,
            v.position.y,
            v.position.z,
            v.normal.x,
            v.normal.y,
            v.normal.z,
        ] {
            mix(&f.to_bits().to_le_bytes());
        }
        mix(&v.colour);
    }
    for &i in &shape.indices {
        mix(&i.to_le_bytes());
    }
    h
}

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
            |x, z| 0.1 * sin_cos(x * 0.4).0 * sin_cos(z * 0.3).1,
            |x, y, z| {
                linear_rgba(
                    ((x + 5.0) * 0.1).clamp(0.0, 1.0),
                    ((y + 0.2) * 2.0).clamp(0.0, 1.0),
                    ((z + 5.0) * 0.1).clamp(0.0, 1.0),
                    1.0,
                )
            },
        );

    let shape = b.finish().expect("all primitives must validate cleanly");
    assert!(shape.vertices.len() > 200);
    assert!(shape.indices.len() > 400);
    assert_eq!(shape.indices.len() % 3, 0);
    // Rebuilding produces the exact bit-identical deterministic digest.
    let digest_a = fnv1a_shape(&shape);
    let mut b2 = MeshBuilder::new();
    b2.add_box(Vec3::new(0.0, 1.0, 0.0), Vec3::new(2.0, 1.0, 1.5), white)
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
            |x, z| 0.1 * sin_cos(x * 0.4).0 * sin_cos(z * 0.3).1,
            |x, y, z| {
                linear_rgba(
                    ((x + 5.0) * 0.1).clamp(0.0, 1.0),
                    ((y + 0.2) * 2.0).clamp(0.0, 1.0),
                    ((z + 5.0) * 0.1).clamp(0.0, 1.0),
                    1.0,
                )
            },
        );
    assert_eq!(digest_a, fnv1a_shape(&b2.finish().unwrap()));
}

#[test]
fn add_shape_composes_transforms_modulates_ao_and_preserves_height_grid_colours() {
    let tuft = Shape::grass_tuft(6, 0.4, 0.6);
    let tint = [100, 200, 50, 255];
    // Non-unit quaternion must be normalized cleanly so normals stay unit length.
    let unnorm_rot = Quat {
        x: 0.0,
        y: 2.0,
        z: 0.0,
        w: 2.0,
    };
    let mut b = MeshBuilder::new();
    b.add_shape(&tuft, Vec3::new(3.0, 1.0, -2.0), unnorm_rot, tint)
        .add_shape(
            &Shape::beveled_cuboid(Vec3::new(0.5, 0.5, 0.5), 0.1),
            Vec3::new(-2.0, 0.5, 0.0),
            Quat::IDENTITY,
            [200, 100, 50, 255],
        );
    let composed = b.finish().expect("add_shape composition validates cleanly");
    assert_eq!(composed.vertices.len(), tuft.vertices.len() + 96);
    // Root vertex AO on tuft (`[118, 130, 110, 255]`) modulated by `tint`.
    assert_eq!(composed.vertices[0].colour, [46, 102, 22, 255]);
    // White cuboid vertices take tint directly.
    assert_eq!(
        composed.vertices[tuft.vertices.len()].colour,
        [200, 100, 50, 255]
    );

    // Per-vertex colour_fn in add_height_grid is preserved verbatim.
    let mut g = MeshBuilder::new();
    g.add_height_grid(
        [0.0, 0.0],
        [2.0, 2.0],
        2,
        2,
        |x, z| 0.25 * x + 0.5 * z,
        |x, _y, z| [(x * 100.0) as u8, (z * 100.0) as u8, 42, 255],
    );
    let grid = g.finish().expect("height grid validates");
    assert!(grid.vertices.iter().any(|v| v.colour == [0, 0, 42, 255]));
    assert!(grid
        .vertices
        .iter()
        .any(|v| v.colour == [200, 200, 42, 255]));
}

#[test]
fn seeded_invalid_mesh_inputs_are_refused() {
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

    // W1 seeds for MeshBuilder::add_shape: zero quat, NaN offset, out-of-bounds index, incomplete tri.
    let valid = Shape::wedge(Vec3::ONE);
    let mut zero_quat = MeshBuilder::new();
    zero_quat.add_shape(
        &valid,
        Vec3::ZERO,
        Quat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        },
        [255; 4],
    );
    assert!(zero_quat.finish().is_err());

    let mut nan_off = MeshBuilder::new();
    nan_off.add_shape(
        &valid,
        Vec3::new(0.0, f32::NAN, 0.0),
        Quat::IDENTITY,
        [255; 4],
    );
    assert!(nan_off.finish().is_err());

    let bad_oob = Shape {
        vertices: vec![Vertex::new(Vec3::ZERO, Vec3::Y)],
        indices: vec![0, 1, 2],
    };
    let mut oob = MeshBuilder::new();
    oob.add_shape(&bad_oob, Vec3::ZERO, Quat::IDENTITY, [255; 4]);
    assert!(oob.finish().is_err());

    let bad_tri = Shape {
        vertices: vec![Vertex::new(Vec3::ZERO, Vec3::Y)],
        indices: vec![0, 0],
    };
    let mut incomplete = MeshBuilder::new();
    incomplete.add_shape(&bad_tri, Vec3::ZERO, Quat::IDENTITY, [255; 4]);
    assert!(incomplete.finish().is_err());

    // Overflowing segment/side/lobe counts must return Err via finish(), never panic.
    let mut ovf_wire = MeshBuilder::new();
    ovf_wire.add_sagging_wire(Vec3::ZERO, Vec3::X, 0.1, 0.01, 2, u32::MAX, [255; 4]);
    assert!(ovf_wire.finish().is_err());

    let mut ovf_wire_seg = MeshBuilder::new();
    ovf_wire_seg.add_sagging_wire(Vec3::ZERO, Vec3::X, 0.1, 0.01, u32::MAX, 3, [255; 4]);
    assert!(ovf_wire_seg.finish().is_err());

    let mut ovf_cyl = MeshBuilder::new();
    ovf_cyl.add_tapered_cylinder(Vec3::ZERO, Vec3::Y, 0.2, 0.1, u32::MAX, true, [255; 4]);
    assert!(ovf_cyl.finish().is_err());

    let mut ovf_arch = MeshBuilder::new();
    ovf_arch.add_arched_roof(Vec3::ZERO, 4.0, 4.0, 2.0, u32::MAX, [255; 4]);
    assert!(ovf_arch.finish().is_err());

    let mut ovf_foliage = MeshBuilder::new();
    ovf_foliage.add_foliage_cluster(Vec3::ZERO, 1.0, u32::MAX, [0.0, 0.0], 1, [255; 4], [255; 4]);
    assert!(ovf_foliage.finish().is_err());
}
