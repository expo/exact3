use crate::field::{Grid, Heightfield};
use exact_game_physics_3d::{mesh_windows::Index, StepError, TriMesh3D};

fn window(mesh: &TriMesh3D, bounds: [[f64; 2]; 2]) -> Vec<usize> {
    let mut result = Vec::new();
    Grid::read(mesh)
        .unwrap()
        .clusters(bounds, |i| result.push(i));
    result.sort_unstable();
    result.dedup();
    result
}

#[test]
fn seeded_missing_cells_are_refused_at_both_sides_of_a_grid_line() {
    let mesh = TriMesh3D::heightfield(
        [3, 2],
        [0.; 2],
        [1.; 2],
        &[0., 1., 0., 1., 0.25, 0., 0.25, 0., 1., 0., 1., 0.],
    )
    .unwrap();
    let (v, triangles) = mesh.topology();
    let ids = mesh.triangle_clusters();
    for x in [-1., 0., 0.25, 1., 2., 2.5, 3., 4.] {
        for z in [-1., 0., 0.25, 1., 2., 2.5] {
            let mut expected = Vec::new();
            for (t, id) in triangles.iter().zip(&ids) {
                let inside = |a: [f32; 3], q| {
                    a.iter().any(|&v| f64::from(v) <= q) && a.iter().any(|&v| f64::from(v) >= q)
                };
                if inside(t.map(|i| v[i as usize].x), x) && inside(t.map(|i| v[i as usize].z), z) {
                    expected.push(*id as usize);
                }
            }
            expected.sort_unstable();
            expected.dedup();
            assert_eq!(window(&mesh, [[x, x], [z, z]]), expected);
            if x == 1. && z == 1. {
                assert!(expected.len() >= 4);
                // [1, 1.25] meets the same cells as its left endpoint.
                // Moving only its lower bound one ulp skips the cells ending at 1.
                let matches = |min| window(&mesh, [[min, 1.25], [z, z]]) == expected;
                assert!(matches(x));
                assert!(!matches(x.next_up()));
            }
        }
    }
    let mut wrong = triangles.to_vec();
    wrong.swap(0, 1);
    assert!(Grid::read(&TriMesh3D::seal(v.to_vec(), wrong).unwrap()).is_none());
}

#[test]
fn the_largest_admitted_grid_seals_and_one_extra_cell_is_refused() {
    let heights = vec![0.; 257 * 257];
    let mesh = TriMesh3D::heightfield([256; 2], [-128.; 2], [1.; 2], &heights).unwrap();
    assert_eq!(mesh.topology().1.len(), 2 * 65536);
    assert_eq!(window(&mesh, [[0.; 2]; 2]), [0]);
    assert!(
        matches!(TriMesh3D::heightfield([65537, 1], [0.; 2], [1.; 2], &[]),
        Err(StepError::Invalid(reason)) if reason.contains("65536"))
    );
}
