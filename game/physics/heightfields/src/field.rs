//! A sampled height field has the saved representation and features of a
//! static mesh. Its two triangles share the least-to-greatest cell diagonal.
use exact_game_math::Vec3 as V;
use exact_game_physics_3d::{mesh_windows, norm_zero, Registration, StepError, TriMesh3D};

/// Register bounded cluster walks for terrain authored as a grid.
pub fn register(reg: Registration) -> Registration {
    mesh_windows::register::<Grid>(reg)
}

/// Include the rolling resistance column with sampled terrain.
pub fn register_rolling(reg: Registration) -> Registration {
    mesh_windows::register_rolling::<Grid>(reg)
}

fn valid(test: bool, repair: &'static str) -> Result<(), StepError> {
    test.then_some(()).ok_or(StepError::Invalid(repair))
}

const MAX_CELLS: u64 = 65_536;
const LIMIT: f32 = 1_048_576.;

/// An upward-wound mesh sealed from a rectangular array of local heights.
pub trait Heightfield: Sized {
    /// Seals a regular grid in local XZ. Each sample is a Y coordinate.
    /// Samples run along +X first, with one more sample than cells on each axis.
    /// Each cell splits from (min X, min Z) to (max X, max Z).
    /// The surface is one-sided and supports bodies approaching from above.
    /// At most 65,536 cells and local coordinates within ±2²⁰ are admitted.
    fn heightfield(
        cells: [u32; 2],
        origin: [f32; 2],
        spacing: [f32; 2],
        heights: &[f32],
    ) -> Result<Self, StepError>;
}

impl Heightfield for TriMesh3D {
    fn heightfield(
        cells: [u32; 2],
        origin: [f32; 2],
        spacing: [f32; 2],
        heights: &[f32],
    ) -> Result<Self, StepError> {
        let [nx, nz] = cells;
        valid(
            nx > 0 && nz > 0,
            "heightfield has no cells. Supply at least one cell on each axis",
        )?;
        valid(
            u64::from(nx) * u64::from(nz) <= MAX_CELLS,
            "heightfield exceeds 65536 cells. Split the field or reduce its resolution",
        )?;
        valid(
            heights.len() as u64 == u64::from(nx + 1) * u64::from(nz + 1),
            "heightfield samples do not fill the grid. Supply (nx + 1) times (nz + 1) heights",
        )?;
        valid(
            origin.iter().all(|v| v.abs() <= LIMIT),
            "heightfield origin outside the local range. Place the terrain with its body pose",
        )?;
        valid(
            spacing.iter().all(|&v| v.is_finite() && v > 0.),
            "invalid heightfield spacing. Supply two positive finite lengths",
        )?;
        valid(
            heights.iter().all(|v| v.abs() <= LIMIT),
            "invalid heightfield height. Supply finite local heights within 1048576 of zero",
        )?;
        let axis = |n, start: f32, step: f32| {
            let coordinate = |i: u32| f64::from(start) + f64::from(step) * f64::from(i);
            valid(
                coordinate(n).abs() <= f64::from(LIMIT),
                "heightfield extent exceeds the local range. Reduce spacing or split the grid",
            )?;
            let points: Vec<_> = (0..=n).map(|i| norm_zero(coordinate(i) as f32)).collect();
            valid(points.windows(2).all(|w| w[0] < w[1]),
                "heightfield coordinates collapse. Increase spacing or move the local origin toward zero")?;
            Ok::<_, StepError>(points)
        };
        let x = axis(nx, origin[0], spacing[0])?;
        let z = axis(nz, origin[1], spacing[1])?;
        let vertices = z
            .iter()
            .zip(heights.chunks_exact(x.len()))
            .flat_map(|(&z, row)| {
                x.iter()
                    .zip(row)
                    .map(move |(&x, &y)| V::new(x, norm_zero(y), z))
            })
            .collect();
        let triangles = (0..nz)
            .flat_map(|z| (0..nx).flat_map(move |x| cell_triangles(nx, x, z)))
            .collect();
        Self::seal(vertices, triangles)
    }
}

fn cell_triangles(nx: u32, x: u32, z: u32) -> [[u32; 3]; 2] {
    let a = z * (nx + 1) + x;
    let d = a + nx + 2;
    [[a, d - 1, d], [a, d, a + 1]]
}

/// Recoverable from the saved mesh, including meshes authored as a grid
/// before the recipe existed. Each triangle contributes one cluster ordinal.
#[derive(Default)]
pub(crate) struct Grid {
    x: Vec<f32>,
    z: Vec<f32>,
    cluster: Vec<u32>,
    flat_cluster: bool,
}

impl mesh_windows::Index for Grid {
    fn read(mesh: &TriMesh3D) -> Option<Self> {
        let (vertices, triangles) = mesh.topology();
        let first = vertices.first()?;
        let stride = vertices.iter().position(|p| p.z != first.z)?;
        if stride < 2 || !vertices.len().is_multiple_of(stride) {
            return None;
        }
        let rows = vertices.len() / stride;
        let cells = (stride - 1).checked_mul(rows - 1)?;
        if cells as u64 > MAX_CELLS || triangles.len() != 2 * cells {
            return None;
        }
        let x: Vec<_> = vertices[..stride].iter().map(|p| p.x).collect();
        let z: Vec<_> = vertices.chunks_exact(stride).map(|row| row[0].z).collect();
        if ![&x, &z]
            .into_iter()
            .all(|axis| axis.windows(2).all(|w| w[0] < w[1]))
        {
            return None;
        }
        let nx = (stride - 1) as u32;
        for (row, &z) in vertices.chunks_exact(stride).zip(&z) {
            if !row.iter().zip(&x).all(|(p, &x)| p.x == x && p.z == z) {
                return None;
            }
        }
        for (i, t) in triangles.chunks_exact(2).enumerate() {
            if t != cell_triangles(nx, i as u32 % nx, i as u32 / nx) {
                return None;
            }
        }
        let cluster = mesh.triangle_clusters();
        let flat_cluster = cluster.iter().all(|&id| id == 0);
        Some(Self {
            x,
            z,
            cluster,
            flat_cluster,
        })
    }

    fn clusters(&self, xz: [[f64; 2]; 2], mut visit: impl FnMut(usize)) {
        let [x, z] = [(&self.x, xz[0]), (&self.z, xz[1])].map(|(edges, [min, max])| {
            let lo = edges
                .partition_point(|&v| f64::from(v) < min)
                .saturating_sub(1);
            let hi = edges
                .partition_point(|&v| f64::from(v) <= max)
                .min(edges.len() - 1);
            lo..hi
        });
        if self.flat_cluster {
            if !x.is_empty() && !z.is_empty() {
                visit(0);
            }
            return;
        }
        for j in z {
            for i in x.clone() {
                let at = 2 * (j * (self.x.len() - 1) + i);
                for &id in &self.cluster[at..at + 2] {
                    visit(id as usize);
                }
            }
        }
    }
}
