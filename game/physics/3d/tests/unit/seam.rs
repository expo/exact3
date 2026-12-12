//! A capsule resting along a floor across its seam with a nearly coplanar,
//! upward-folded triangle: the seam's edge cannot support the floor normal,
//! so no point of the patch may stand on it, in either delivery order.
use super::*;

/// The scene's placement: a turn about Y and a shift, so the seam lies at
/// coordinates a binary32 clip rounds either side of.
fn placed(v: V) -> V {
    Quat::from_axis_angle(V::Y, 0.37).rotate(v) + V::new(0.13, 0., 0.29)
}

fn floor() -> TriMesh3D {
    let v = [
        V::new(-1., 0., -1.),
        V::new(-1., 0., 1.),
        V::new(1., 0., -1.),
        V::new(1., 0., 1.),
        // Folded up: one hundredth of a unit over half a unit.
        V::new(1.5, 0.005, 0.),
    ];
    TriMesh3D::seal(v.map(placed).into(), vec![[0, 1, 2], [1, 3, 2], [2, 3, 4]]).unwrap()
}

/// Every point of the patch whose mesh feature its triangle does not admit,
/// for a capsule crossing the seam at `turn` about Y through `z`.
fn unadmitted(flip: bool, turn: f32, z: f32, seed: bool) -> (usize, Vec<String>) {
    let m = floor();
    let mesh = Geometry {
        kind: Kind::Mesh(Shared::new(m.clone())),
        centre: V::ZERO,
        axes: [V::X, V::Y, V::Z],
    };
    let capsule = Geometry {
        kind: Kind::Round {
            radius: 0.1,
            half: 0.4,
        },
        centre: placed(V::new(0.8, 0.09, z)),
        axes: [V::new(0., -1., 0.), V::X, V::Z]
            .map(|v| Quat::from_axis_angle(V::Y, turn + 0.37).rotate(v)),
    };
    let mut s = GeoScratch {
        span_admission_seed: seed,
        ..Default::default()
    };
    let (a, b) = (mesh.part(0), capsule.part(0));
    let p = match flip {
        false => contact(&a, &b, V::ZERO, 0.005, &mut s),
        true => contact(&b, &a, V::ZERO, 0.005, &mut s).flip(),
    };
    let mut found = Vec::new();
    for pt in &p.points[..p.count] {
        let (i, feature) = ((pt.feature[0] / 7) as usize, (pt.feature[0] % 7) as usize);
        if !mesh::admits(&m, i, feature, pt.a, V::Y) {
            found.push(format!(
                "point {:?} on triangle {i} feature {feature}",
                pt.a
            ));
        }
    }
    (p.count, found)
}

fn seam_failures(seed: bool) -> Vec<String> {
    let mut found = Vec::new();
    for flip in [false, true] {
        for k in 0..400 {
            let (turn, z) = (0.0007 * k as f32 + 0.01, 0.05 + 0.00191 * k as f32);
            let (count, bad) = unadmitted(flip, turn, z, seed);
            assert!(count >= 1, "delivered flipped {flip}: no contact");
            found.extend(
                bad.into_iter()
                    .map(|b| format!("flipped {flip} turn {turn}: {b}")),
            );
        }
    }
    found
}

#[test]
fn a_span_end_on_a_folded_seam_is_not_kept() {
    let found = seam_failures(false);
    assert!(found.is_empty(), "{found:#?}");
}

/// Seed: span ends kept without admission stand on the seam's edge.
#[test]
fn seeded_unadmitted_span_end_is_refused() {
    assert!(
        !seam_failures(true).is_empty(),
        "no span end stood on the seam"
    );
}

#[derive(Clone, Copy, Debug)]
enum Split {
    None,
    Face,
    Crease,
}

fn flat_fold(rise: Option<f32>, split: Split) -> Geometry {
    let mut vertices = vec![
        V::new(0., 0., -2.),
        V::new(0., 0., 2.),
        V::new(-2., 0., 0.),
        V::new(2., rise.unwrap_or_default(), 0.),
    ];
    let mut faces = match split {
        Split::None => vec![[1, 0, 2]],
        Split::Face => {
            vertices.push(V::new(-0.05, 0., 0.1));
            vec![[1, 0, 4], [0, 2, 4], [2, 1, 4]]
        }
        Split::Crease => {
            vertices.extend([V::ZERO, V::new(-1., 0., -1.), V::new(-1., 0., 1.)]);
            vec![[4, 0, 5], [4, 5, 6], [1, 4, 6], [5, 2, 6]]
        }
    };
    if rise.is_some() {
        match split {
            Split::Crease => faces.extend([[0, 4, 3], [4, 1, 3]]),
            _ => faces.push([0, 1, 3]),
        }
    }
    surface(vertices, faces)
}

fn surface(vertices: Vec<V>, faces: Vec<[u32; 3]>) -> Geometry {
    Geometry {
        kind: Kind::Mesh(Shared::new(TriMesh3D::seal(vertices, faces).unwrap())),
        centre: V::ZERO,
        axes: [V::X, V::Y, V::Z],
    }
}

fn approach(
    mesh: &Geometry,
    centre: V,
    axis: V,
    (radius, half): (f32, f32),
    travel: V,
    flip: bool,
) -> (Patch, u64) {
    let capsule = Geometry {
        kind: Kind::Round { radius, half },
        centre,
        axes: [axis.cross(V::Z), axis, V::Z],
    };
    let (a, b) = (mesh.part(0), capsule.part(0));
    let mut s = GeoScratch {
        capsule_travel: Some([travel; 2]),
        ..Default::default()
    };
    let p = if flip {
        contact(&b, &a, V::ZERO, 0.005, &mut s).flip()
    } else {
        contact(&a, &b, V::ZERO, 0.005, &mut s)
    };
    (p, s.triangle_tests)
}

/// Only the incoming end reaches the flat triangle at the foot of the fold.
/// Neither reversing the core nor swapping the colliders changes its anchor.
#[test]
fn only_an_end_entering_across_a_concave_edge_gets_face_support() {
    for (rise, split) in [
        (None, Split::None),
        (Some(-0.4), Split::None),
        (Some(0.4), Split::None),
        (Some(0.4), Split::Face),
    ] {
        let mesh = flat_fold(rise, split);
        for axis in [V::X, -V::X] {
            for (travel, reaches) in [
                (V::new(-0.3, -0.05, 0.), true),
                (V::new(-0.3, -0.095, 0.), true), // enters the triangle within the band
                (V::new(-0.3, -0.06, 2.2), true), // leaves the triangle within the band
                (V::new(-0.3, -0.05, 2.4), false), // leaves before the band
                (V::new(0.3 - 0.45, -0.05, 0.), false), // stops on the crease
                (V::new(-0.1, -0.05, 0.), false), // short of the edge
                (V::new(-0.3, -0.2, 0.), false),  // past the plane before the edge
                (V::new(-0.3, -0.05, 5.), false), // beyond the finite triangle
            ] {
                for flip in [false, true] {
                    let (p, _) = approach(
                        &mesh,
                        V::new(0.45, 0.15, 0.),
                        axis,
                        (0.1, 0.3),
                        travel,
                        flip,
                    );
                    let face = p.points[..p.count].iter().find(|pt| pt.feature[0] == 6);
                    assert_eq!(
                        face.is_some(),
                        reaches && rise == Some(0.4),
                        "rise {rise:?}, split {split:?}, travel {travel:?}"
                    );
                    if let Some(pt) = face {
                        assert_eq!(p.n, V::Y);
                        assert!(pt.a.x < 0. && pt.a.z.abs() <= 2. + pt.a.x);
                        let time = (pt.a.x - pt.b.x) / travel.x;
                        assert!((0.05 + time * travel.y).abs() <= 0.005001);
                        assert!((pt.b - V::new(0.15, 0.05, 0.)).length() < 1e-6);
                        assert!(((pt.b - pt.a).dot(p.n) - 0.05).abs() < 1e-6);
                    }
                }
            }
        }
    }
}

/// The path through the middle vertex touches both crease triangles for
/// only an instant. A third triangle holds the end after entry.
#[test]
fn a_split_crease_keeps_the_entry_through_its_vertex() {
    for split in [Split::None, Split::Crease] {
        let mesh = flat_fold(Some(0.125), split);
        for (z, travel, enters) in [
            (0., V::new(-0.5, -0.09375, 0.), true),
            (0.2, V::new(-0.5, -0.09375, -0.4), true),
            (-0.2, V::new(-0.5, -0.09375, 0.4), true),
            (0., V::new(-0.5, -0.125, 0.), true),
            (0., V::new(-0.5, -0.125, 4.), false), // grazes the corner
        ] {
            let (p, _) = approach(
                &mesh,
                V::new(0.5, 0.1875, z),
                V::X,
                (0.125, 0.25),
                travel,
                false,
            );
            let face = p.points[..p.count].iter().any(|pt| pt.feature[0] == 6);
            assert_eq!(face, enters, "{split:?} {travel:?}");
        }
    }
}

/// The projected path passes through the open end of the crease at 3/5
/// of a tick. Changing only the normal velocity leaves that entry unchanged.
#[test]
fn a_path_through_the_rim_keeps_its_edge_witness() {
    let mesh = surface(
        vec![
            V::new(1., -1., 0.),
            V::ZERO,
            V::new(-2.1, -0.5, 2.6),
            V::new(0.125, 0.125, -0.125),
        ],
        vec![[0, 1, 2], [1, 0, 3]],
    );
    for normal in [0., 3.] {
        let step = 1. / 33554432.;
        let travel = V::new(-0.2080078125, -0.1982421875, 0.265625) - V::splat(normal * step);
        for offset in [-step, 0., step] {
            let (p, _) = approach(
                &mesh,
                V::new(0.4404296875, -0.0029296875, -0.09375),
                V::new(0.8, -0.6, 0.),
                (0.11328125, 0.3125),
                travel + V::new(offset, -offset, 0.),
                false,
            );
            let face = p.points[..p.count].iter().any(|pt| pt.feature[0] == 6);
            assert_eq!(face, offset > 0., "travel {travel:?}, offset {offset}");
        }
    }
}

/// The leading end reaches the band on the diagonal of two coplanar
/// triangles. Clipping either winding has to give the same crossing time.
#[test]
fn the_contact_band_has_no_gap_at_an_internal_edge() {
    for split in [Split::None, Split::Face] {
        let mesh = flat_fold(Some(0.125), split);
        let (p, _) = approach(
            &mesh,
            V::new(0.5, 0.1875, -0.53),
            V::X,
            (0.125, 0.25),
            V::new(-0.38, -0.07666667, 0.),
            false,
        );
        assert!(
            p.points[..p.count].iter().any(|pt| pt.feature[0] == 6),
            "{split:?}"
        );
    }
}

/// The first triangle after the crease holds the end for less than one
/// binary32 time step. The next triangle carries it into the band.
#[test]
fn a_short_first_interval_carries_the_crease_entry() {
    for split in [Split::None, Split::Face] {
        let mesh = flat_fold(Some(0.125), split);
        let (p, _) = approach(
            &mesh,
            V::new(0.5, 0.1875, 2.5),
            V::X,
            (0.125, 0.25),
            V::new(-0.5, -0.09375, -1.000001),
            false,
        );
        assert!(
            p.points[..p.count].iter().any(|pt| pt.feature[0] == 6),
            "{split:?}"
        );
    }
}

/// One end of the edge sits above the representative plane of this cluster.
/// Only the opposite vertex of the neighbour determines the fold direction.
#[test]
fn a_slightly_warped_cluster_keeps_the_incident_fold_direction() {
    for rise in [-0.4, 0.4] {
        let mesh = surface(
            vec![
                V::new(0., 0.00002, -2.),
                V::new(0., 0., 2.),
                V::new(-20., 0., -2.),
                V::new(-20., 0., 2.),
                V::new(2., rise, 0.),
            ],
            vec![[1, 2, 3], [1, 0, 2], [0, 1, 4]],
        );
        let (p, _) = approach(
            &mesh,
            V::new(0.375, 0.1875, 0.),
            V::X,
            (0.125, 0.25),
            V::new(-0.25, -0.09375, 0.),
            false,
        );
        let face = p.points[..p.count].iter().any(|pt| pt.feature[0] == 6);
        assert_eq!(face, rise > 0., "rise {rise}");
    }
}

/// The band ends less than one binary32 step after the crease. A slightly
/// faster descent is already below the band on entry.
#[test]
fn a_short_contact_band_still_overlaps_the_face() {
    let Kind::Mesh(fold) = flat_fold(Some(0.02), Split::None).kind else {
        unreachable!()
    };
    let (vertices, faces) = fold.topology();
    let mut errors = Vec::new();
    for x in [0., 3., -3.] {
        let shift = V::X * x;
        let mesh = surface(
            vertices.iter().map(|&p| p + shift).collect(),
            faces.to_vec(),
        );
        for (dx, descent, reaches) in [
            (-0.5, 0.04, true),
            (-0.5, 0.04000001, false),
            (-0.49999997, 0.04, false),
            (-0.50000012, 0.04000001, true),
        ] {
            let (p, _) = approach(
                &mesh,
                V::new(0.5, 0.14, 0.) + shift,
                V::X,
                (0.125, 0.25),
                V::new(dx, -descent, 0.),
                false,
            );
            let face = p.points[..p.count].iter().any(|pt| pt.feature[0] == 6);
            if face != reaches {
                errors.push((x, dx, descent, face));
            }
        }
    }
    assert!(
        errors.is_empty(),
        "shift, travel, descent, admitted {errors:?}"
    );
}

/// The end crosses the crease just before leaving through the tip of the
/// triangle. Rounding its path to mesh coordinates can hide that interval.
#[test]
fn a_translated_corner_keeps_a_short_crossing() {
    let Kind::Mesh(fold) = flat_fold(Some(0.125), Split::None).kind else {
        unreachable!()
    };
    let (vertices, faces) = fold.topology();
    for x in [0., -1024., 1024.] {
        let shift = V::X * x;
        let mesh = surface(
            vertices.iter().map(|&p| p + shift).collect(),
            faces.to_vec(),
        );
        for (dx, enters) in [(-0.250055, true), (-0.250025, false)] {
            let (p, _) = approach(
                &mesh,
                V::new(0.4375, 0.1875, 1.8125) + shift,
                V::X,
                (0.125, 0.25),
                V::new(dx, -0.08, 0.25004),
                false,
            );
            let face = p.points[..p.count].iter().any(|pt| pt.feature[0] == 6);
            assert_eq!(face, enters, "shift {x}, travel {dx}");
        }
    }
}

/// The normal's X and Z terms nearly cancel. Rotating the triangle's
/// indices changes the projection origin, but cannot change which end lands.
#[test]
fn cancelling_projections_keep_the_same_crossing_at_every_origin() {
    let shift = V::new(1440., 0., -540.);
    let vertices = [
        V::new(0., -2., 0.),
        V::new(0., 2., 0.),
        V::new(-4000., 0., 1500.),
        V::X,
    ]
    .map(|p| p + shift);
    for face in [[2, 0, 1], [0, 1, 2], [1, 2, 0]] {
        let mesh = surface(vertices.into(), vec![face, [1, 0, 3]]);
        let (p, _) = approach(
            &mesh,
            V::new(0.5, 0., 0.1875) + shift,
            V::X,
            (0.1328125, 0.25),
            V::new(-0.203135, 0., -0.0625),
            false,
        );
        assert!(
            p.points[..p.count].iter().any(|pt| pt.feature[0] == 6),
            "{face:?}"
        );
    }
}

/// The radius magnifies the rounding of the stored normal. Moving the
/// opposite vertex farther away cannot change entry at the crease.
#[test]
fn a_large_capsule_reaches_the_crease_on_a_small_face() {
    let n = V::new(0.31622776, 0., 0.9486833);
    for size in [1., 32.] {
        let mesh = surface(
            vec![
                V::new(0., -2., 0.),
                V::new(0., 2., 0.),
                V::new(-3. * size, 0., size),
                V::X,
            ],
            vec![[0, 1, 2], [1, 0, 3]],
        );
        let contacts = [
            V::new(-0.25001, 0., -0.0625),
            V::new(-0.251598, 0., -0.067263), // leaves the band before the crease
            V::new(-0.26, 0., -0.053913),     // finishes just inside the band
        ]
        .map(|travel| {
            let (p, _) = approach(
                &mesh,
                n * 512. + V::new(0.5, 0., 0.0625),
                V::X,
                (512., 0.25),
                travel,
                false,
            );
            p.points[..p.count].iter().any(|pt| pt.feature[0] == 6)
        });
        assert_eq!(contacts, [true, false, true], "size {size}");
    }
}

/// Equal endpoint coordinates put the first end directly over the crease.
/// A single binary32 step beyond it must still count as crossing.
#[test]
fn stopping_on_an_oblique_crease_does_not_enter_the_face() {
    let x = -0.125_f32;
    let z = 0.15625_f32;
    for (a, b, dx, stop) in [
        (V::new(9., -9., 0.), V::new(-3., 3., 0.), x, z),
        (
            V::new(3., -1.875, -1.125),
            V::new(-1., 0.625, 0.375),
            x.next_down(),
            z.next_down(),
        ),
    ] {
        let mesh = surface(
            vec![a, b, V::new(-3., -3., 6.), V::new(3., 3., -5.875)],
            vec![[0, 1, 2], [1, 0, 3]],
        );
        for (dz, enters) in [
            (stop.next_down(), false),
            (stop, false),
            (stop.next_up(), true),
        ] {
            let (p, _) = approach(
                &mesh,
                V::new(0.25, 0.140625, -0.09375),
                V::new(0.8, -0.6, 0.),
                (0.109375, 0.078125),
                V::new(dx, dx, dz),
                false,
            );
            let face = p.points[..p.count].iter().any(|pt| pt.feature[0] == 6);
            assert_eq!(face, enters, "crease {a:?} to {b:?}, travel {dz}");
        }
    }
}

/// The neighbour's opposite vertex is close to the near end of a long
/// edge. Subtracting the far end in binary32 can reverse the fold.
#[test]
fn a_long_edge_keeps_the_sign_of_a_shallow_fold() {
    let n = V::new(0., 4000., -2062.).normalize_or_zero();
    for (y, concave) in [(-0.129025, false), (-0.128725, true)] {
        let mesh = surface(
            vec![
                V::ZERO,
                V::X,
                V::new(0., -2062., -4000.),
                V::new(-0.05, y, -0.25),
            ],
            vec![[0, 1, 2], [0, 2, 3]],
        );
        let (p, _) = approach(
            &mesh,
            V::new(-0.5, -0.5155, -1.) + n * 0.1875,
            V::X,
            (0.125, 0.25),
            V::X * 0.5 - n * 0.09375,
            false,
        );
        let face = p.points[..p.count].iter().any(|pt| pt.feature[0] == 6);
        assert_eq!(face, concave, "opposite vertex y {y}");
    }
}

#[test]
fn coincident_mesh_projections_keep_both_capsule_arms() {
    let mesh = flat_fold(Some(0.4), Split::None);
    // Choose one gap for exact coincidence and one for a one-ulp offset.
    for (gap, incoming) in [(0.0078125, -0.25), (0.0625, (-0.25f32).next_up())] {
        for axis in [V::X, -V::X] {
            for flip in [false, true] {
                let (p, _) = approach(
                    &mesh,
                    V::new(0., 0.125 + gap, 0.),
                    axis,
                    (0.125, 0.25),
                    V::new(-1., -2. * (gap - 0.005), 0.),
                    flip,
                );
                assert_eq!(p.count, 2);
                assert_eq!(p.n, V::Y);
                let [a, b, ..] = p.points;
                let (left, right) = if axis == V::X { (a, b) } else { (b, a) };
                assert_eq!(left.a, V::X * -0.25);
                assert_eq!(right.a, V::X * incoming);
                assert_eq!(b.b - a.b, axis * 0.5);
            }
        }
    }
}

#[test]
fn a_diagonal_crease_crossing_visits_a_strip_of_the_grid() {
    for (n, distant) in [(8u32, false), (64, false), (64, true)] {
        let mut vertices = Vec::new();
        let mut faces = Vec::new();
        for z in 0..=n {
            for x in 0..=n {
                vertices.push(V::new(-(x as f32), 0., z as f32));
                if x < n && z < n {
                    let a = z * (n + 1) + x;
                    let b = a + n + 1;
                    faces.extend([[a, a + 1, b], [b, a + 1, b + 1]]);
                }
            }
        }
        faces.push([0, n + 1, vertices.len() as u32]);
        vertices.push(V::new(1., 0.2, 0.));
        if distant {
            let i = vertices.len() as u32;
            vertices.extend([
                V::new(1e8, 0., 0.),
                V::new(1e8, 0., 1.),
                V::new(1e8 + 16., 0., 0.),
            ]);
            faces.push([i, i + 1, i + 2]);
        }
        let mesh = surface(vertices, faces);
        let size = n as f32;
        let (patch, triangles) = approach(
            &mesh,
            V::new(0.5, 0.1875, 0.),
            V::X,
            (0.125, 0.25),
            V::new(-size, -0.0625, size),
            false,
        );
        assert!(patch.points[..patch.count]
            .iter()
            .any(|pt| pt.feature[0] == 6));
        println!("{n} by {n} grid, distant {distant}, {triangles} triangles visited");
        // Each end crosses at most two rows of cells per column, including
        // touches on the diagonal. Allow a third row for padded node bounds.
        assert!(
            triangles <= 12 * u64::from(n),
            "{triangles} triangles on a {n} by {n} grid"
        );
    }
}
