//! Regression and W1 refusal tests for `game/3d/src/arch/` and
//! [`Shape::try_heightfield_bounds`] (`LLP 1233.000` D4.1).

use exact_game_3d::{Shape, Solids, Vertex, MAX_HEIGHTFIELD_VERTICES};
use exact_game_core::math::{sin_cos, Vec3};

fn signed_volume(shape: &Shape) -> f32 {
    let mut sum = 0.0f32;
    for tri in shape.indices.chunks_exact(3) {
        let a = shape.vertices[tri[0] as usize].position;
        let b = shape.vertices[tri[1] as usize].position;
        let c = shape.vertices[tri[2] as usize].position;
        sum += a.dot(b.cross(c));
    }
    sum / 6.0
}

fn reference_heightfield(
    cols: u32,
    rows: u32,
    size_x: f32,
    size_z: f32,
    height: impl Fn(f32, f32) -> f32,
) -> Shape {
    let vx = (cols + 1) as usize;
    let vz = (rows + 1) as usize;
    let dx = size_x / cols as f32;
    let dz = size_z / rows as f32;
    let x0 = -size_x * 0.5;
    let z0 = -size_z * 0.5;
    let mut hs = vec![0.0f32; vx * vz];
    for iz in 0..vz {
        let z = z0 + iz as f32 * dz;
        for ix in 0..vx {
            let x = x0 + ix as f32 * dx;
            hs[iz * vx + ix] = height(x, z);
        }
    }
    let mut vertices = Vec::with_capacity(vx * vz);
    for iz in 0..vz {
        let z = z0 + iz as f32 * dz;
        let iz_m = iz.saturating_sub(1);
        let iz_p = (iz + 1).min(vz - 1);
        let span_z = (iz_p - iz_m) as f32 * dz;
        for ix in 0..vx {
            let x = x0 + ix as f32 * dx;
            let ix_m = ix.saturating_sub(1);
            let ix_p = (ix + 1).min(vx - 1);
            let span_x = (ix_p - ix_m) as f32 * dx;
            let dh_dx = (hs[iz * vx + ix_p] - hs[iz * vx + ix_m]) / span_x;
            let dh_dz = (hs[iz_p * vx + ix] - hs[iz_m * vx + ix]) / span_z;
            let n = Vec3::new(-dh_dx, 1.0, -dh_dz).normalize_or_zero();
            vertices.push(Vertex::new(Vec3::new(x, hs[iz * vx + ix], z), n));
        }
    }
    let mut indices = Vec::with_capacity((cols * rows * 6) as usize);
    for iz in 0..rows {
        for ix in 0..cols {
            let a = iz * (cols + 1) + ix;
            let b = a + 1;
            let c = a + (cols + 1);
            let d = c + 1;
            indices.extend([a, c, b, b, c, d]);
        }
    }
    Shape { vertices, indices }
}

#[test]
fn architectural_and_organic_shapes_validate_and_have_outward_winding() {
    let mut solids = Solids::new();
    let closed = [
        (
            "beveled_cuboid",
            Shape::beveled_cuboid(Vec3::new(1.0, 0.8, 0.6), 0.12),
        ),
        ("wedge", Shape::wedge(Vec3::new(1.0, 0.7, 1.2))),
        ("gable_roof", Shape::gable_roof(1.2, 0.9, 1.5, 0.15)),
        ("arch", Shape::arch(1.8, 2.4, 0.35, 0.5, 16)),
        (
            "extrude_concave",
            Shape::extrude_polygon(
                &[
                    [0.0, 0.0],
                    [2.0, 0.0],
                    [2.0, 1.0],
                    [1.0, 1.0],
                    [1.0, 2.0],
                    [0.0, 2.0],
                ],
                0.5,
            ),
        ),
        (
            "lathe_pedestal",
            Shape::lathe(&[[0.4, 0.0], [0.28, 0.2], [0.22, 0.7], [0.36, 0.9]], 16),
        ),
    ];
    for (name, shape) in closed {
        let vol = signed_volume(&shape);
        assert!(
            vol > 0.01,
            "{name} should have positive outward volume, got {vol}"
        );
        solids.shape(shape);
    }

    let terrain = Shape::heightfield(16, 16, 20.0, 20.0, |x, z| {
        0.5 * sin_cos(x * 0.25).0 * sin_cos(z * 0.25).1
    });
    assert!(terrain.vertices.iter().all(|v| v.normal.y > 0.5));
    solids.shape(terrain);

    let tuft = Shape::grass_tuft(8, 0.35, 0.55);
    assert!(
        tuft.vertices.iter().any(|v| v.colour[0] < 140),
        "root AO baked"
    );
    assert!(
        tuft.vertices.iter().any(|v| v.colour[0] == 255),
        "bright tips"
    );
    solids.shape(tuft);
}

#[test]
fn starter_3d_and_sub_1e5_heightfields_are_bit_identical_to_reference() {
    let starter_fn = |x: f32, z: f32| {
        let r2 = x * x + z * z;
        let flat = ((r2 - 110.0) / 220.0).clamp(0.0, 1.0);
        let (sx, cx) = sin_cos(x * 0.09 + 0.6);
        let (sz, cz) = sin_cos(z * 0.08 - 0.4);
        let (sx2, _) = sin_cos(x * 0.17 - z * 0.12);
        flat * (2.6 + 2.4 * sx * cz + 1.6 * cx * sz + 0.9 * sx2)
    };
    let actual = Shape::heightfield(36, 36, 120.0, 120.0, starter_fn);
    let expected = reference_heightfield(36, 36, 120.0, 120.0, starter_fn);
    assert_eq!(actual.indices, expected.indices);
    assert_eq!(actual.vertices.len(), expected.vertices.len());
    for (a, b) in actual.vertices.iter().zip(expected.vertices.iter()) {
        assert_eq!(a.position.x.to_bits(), b.position.x.to_bits());
        assert_eq!(a.position.y.to_bits(), b.position.y.to_bits());
        assert_eq!(a.position.z.to_bits(), b.position.z.to_bits());
        assert_eq!(a.normal.x.to_bits(), b.normal.x.to_bits());
        assert_eq!(a.normal.y.to_bits(), b.normal.y.to_bits());
        assert_eq!(a.normal.z.to_bits(), b.normal.z.to_bits());
        assert_eq!(a.colour, [255; 4]);
    }

    // Boundary extent < 1e-5: min_span = 0.0 preserves exact un-floored normals.
    let tiny_fn = |x: f32, z: f32| 0.5 * x + 0.25 * z;
    let tiny_actual = Shape::heightfield(4, 4, 4e-6, 4e-6, tiny_fn);
    let tiny_expected = reference_heightfield(4, 4, 4e-6, 4e-6, tiny_fn);
    assert_eq!(tiny_actual.indices, tiny_expected.indices);
    for (a, b) in tiny_actual
        .vertices
        .iter()
        .zip(tiny_expected.vertices.iter())
    {
        assert_eq!(a.normal.x.to_bits(), b.normal.x.to_bits());
        assert_eq!(a.normal.y.to_bits(), b.normal.y.to_bits());
        assert_eq!(a.normal.z.to_bits(), b.normal.z.to_bits());
    }
}

#[test]
fn seeded_try_heightfield_bounds_refuses_overflow_cap_and_bad_inputs() {
    assert!(Shape::try_heightfield_bounds([1.0, 0.0], [1.0, 2.0], 2, 2, 0.0, |_, _| 0.0).is_err());
    assert!(Shape::try_heightfield_bounds([0.0, 0.0], [1.0, 1.0], 0, 2, 0.0, |_, _| 0.0).is_err());
    assert!(Shape::try_heightfield_bounds([0.0, 0.0], [1.0, 1.0], 2, 2, -1.0, |_, _| 0.0).is_err());
    assert!(
        Shape::try_heightfield_bounds([0.0, 0.0], [1.0, 1.0], 2, 2, 0.0, |_, _| f32::NAN).is_err()
    );
    // Vertex count exceeding MAX_HEIGHTFIELD_VERTICES must fail closed without OOM.
    let over_cap =
        Shape::try_heightfield_bounds([0.0, 0.0], [10.0, 10.0], 2048, 2048, 1e-5, |_, _| 0.0);
    assert!(over_cap.is_err());
    assert!(over_cap
        .unwrap_err()
        .contains(&MAX_HEIGHTFIELD_VERTICES.to_string()));
    // u32::MAX segment overflow must fail closed.
    assert!(
        Shape::try_heightfield_bounds([0.0, 0.0], [10.0, 10.0], u32::MAX, 2, 1e-5, |_, _| 0.0)
            .is_err()
    );
}

#[test]
#[should_panic(
    expected = "bevel 0.5 must be smaller than every half extent Vec3 { x: 1.0, y: 0.5, z: 1.0 }"
)]
fn seeded_oversized_bevel_is_refused() {
    Shape::beveled_cuboid(Vec3::new(1.0, 0.5, 1.0), 0.5);
}

#[test]
#[should_panic(expected = "an arch's height (0.5) must be at least half its span (1)")]
fn seeded_arch_shorter_than_radius_is_refused() {
    Shape::arch(2.0, 0.5, 0.3, 0.4, 12);
}

#[test]
#[should_panic(expected = "non-zero area")]
fn seeded_degenerate_polygon_is_refused() {
    Shape::extrude_polygon(&[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]], 0.5);
}
