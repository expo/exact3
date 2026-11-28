use super::*;
use exact_game_collide::{Collider, Shape};
use exact_game_core::Data;
use exact_game_data::Shared;
use exact_game_spatial::Aabb;
mod clip;
mod mass;
mod mesh;
mod poly;
pub(crate) mod query_shapes;
mod rounded;
pub use mesh::TriMesh3D;
pub use poly::ConvexHull3D;

fn shape_record<T: Data>(name: &'static str, topology: &'static str) -> exact_game_data::Shape {
    use exact_game_data::{fnv1a, Field, Record, Shape};
    Shape::Record(Record {
        id: fnv1a(name.as_bytes()),
        name,
        fields: vec![
            Field {
                tag: 0,
                name: "vertices",
                shape: Vec::<V>::shape(),
                default: None,
            },
            Field {
                tag: 1,
                name: topology,
                shape: T::shape(),
                default: None,
            },
        ],
    })
}
#[derive(Clone, Debug, PartialEq, Data)]
#[data(name = "exact.physics.shapes_3d")]
pub struct Shapes3D {
    hulls: Shared<Vec<Shared<ConvexHull3D>>>,
    meshes: Shared<Vec<Shared<TriMesh3D>>>,
}
impl Shapes3D {
    pub fn seal(hulls: Vec<ConvexHull3D>, meshes: Vec<TriMesh3D>) -> Result<Self, StepError> {
        Ok(Self {
            hulls: Shared::new(hulls.into_iter().map(Shared::new).collect()),
            meshes: Shared::new(meshes.into_iter().map(Shared::new).collect()),
        })
    }
}
#[derive(Clone)]
enum Kind {
    Empty,
    Round { radius: f32, half: f32 },
    Box(V),
    Hull(Shared<ConvexHull3D>),
    Mesh(Shared<TriMesh3D>),
}
#[derive(Clone)]
pub(crate) struct Geometry {
    kind: Kind,
    centre: V,
    axes: [V; 3],
}
impl Geometry {
    #[cfg(physics_profile)]
    pub(crate) fn profile_shape(&self) -> usize {
        match self.kind {
            Kind::Box(_) => 0,
            Kind::Round { half: 0., .. } => 1,
            Kind::Round { .. } => 2,
            Kind::Hull(_) => 3,
            Kind::Mesh(_) => 4,
            Kind::Empty => unreachable!("an empty shape has no parts"),
        }
    }

    pub fn read(
        c: Option<Collider>,
        w: &World,
        e: Entity,
        owner: Entity,
    ) -> Result<Self, StepError> {
        let axes = [V::X, V::Y, V::Z];
        let Some(c) = c else {
            return Ok(Self {
                kind: Kind::Empty,
                centre: V::ZERO,
                axes,
            });
        };
        let reference = w.get::<ShapeRef>(e).map(|row| *row);
        let table = reference.map(|_| w.resource::<Shapes3D>());
        let motion = if reference.is_some_and(|r| r.table_kind == 2) {
            w.require::<RigidBody3D>(owner).motion_kind
        } else {
            MotionKind::STATIC
        };
        Self::from_shape(c, reference, table.as_deref(), motion)
    }

    pub(super) fn from_shape(
        c: Collider,
        reference: Option<ShapeRef>,
        table: Option<&Shapes3D>,
        motion: u8,
    ) -> Result<Self, StepError> {
        let kind = if let Some(r) = reference {
            let table = table.ok_or(StepError::Invalid("shape reference"))?;
            match r.table_kind {
                1 => table.hulls.get(r.ordinal as usize).cloned().map(Kind::Hull),
                2 if motion == MotionKind::STATIC => table
                    .meshes
                    .get(r.ordinal as usize)
                    .cloned()
                    .map(Kind::Mesh),
                _ => None,
            }
            .ok_or(StepError::Invalid("shape reference"))?
        } else {
            match c.shape {
                Shape::Box { half } => {
                    check_vec3(half)?;
                    valid(half.x.min(half.y).min(half.z) > 0., "box extents")?;
                    Kind::Box(half)
                }
                shape => {
                    let (radius, half) = match shape {
                        Shape::Sphere { radius } => (radius, 0.),
                        Shape::Capsule {
                            radius,
                            half_height,
                        } => (radius, half_height),
                        _ => unreachable!(),
                    };
                    valid(
                        check_finite(radius)? > 0. && check_finite(half)? >= 0.,
                        "rounded primitive",
                    )?;
                    Kind::Round { radius, half }
                }
            }
        };
        Ok(Self {
            kind,
            centre: check_vec3(c.offset)?,
            axes: [V::X, V::Y, V::Z],
        })
    }
    pub fn attach(&mut self, local: Pose) {
        self.centre = local.transform(self.centre);
        self.axes = self.axes.map(|v| local.rotation.rotate(v));
    }
    fn vector(&self, v: V) -> V {
        self.axes[0] * v.x + self.axes[1] * v.y + self.axes[2] * v.z
    }
    fn inverse_rotate(&self, v: V) -> V {
        vec3(self.axes.map(|a| a.dot(v)))
    }
    fn vertex(&self, v: V) -> V {
        self.centre + self.vector(v)
    }
    pub fn place(&self, b: &Body, out: &mut Self) {
        out.centre = b.origin() + b.rot.rotate(self.centre);
        out.axes = self.axes.map(|v| b.rot.rotate(v));
    }
    pub fn placed(&self, b: &Body) -> Self {
        let mut out = self.clone();
        self.place(b, &mut out);
        out
    }
    pub fn len(&self) -> usize {
        match &self.kind {
            Kind::Empty => 0,
            Kind::Mesh(m) => m.clusters.len(),
            _ => 1,
        }
    }
    pub fn part(&self, i: usize) -> Part<'_> {
        Part(self, i)
    }
    pub fn cluster_intersects(&self, i: usize, other: Aabb, slop: f32) -> bool {
        let Kind::Mesh(mesh) = &self.kind else {
            return true;
        };
        mesh.intersects(self, i, other, slop)
    }
    pub fn bounds(&self, margin: f32) -> Aabb {
        let (lo, hi) = match &self.kind {
            Kind::Empty => (V::ZERO, V::ZERO),
            Kind::Round { radius, half } => {
                let half = self.axes[1] * *half;
                let d = maxv(half, -half) + V::splat(*radius);
                return bounds(&[self.centre - d, self.centre + d], margin);
            }
            Kind::Box(h) => (-*h, *h),
            Kind::Hull(h) => (h.lo, h.hi),
            Kind::Mesh(m) => (m.lo, m.hi),
        };
        let mid = self.vertex((lo + hi) * 0.5);
        let h = (hi - lo) * 0.5;
        let [x, y, z] = self.axes.map(|v| maxv(v, -v));
        let d = x * h.x + y * h.y + z * h.z + V::splat(margin);
        Aabb {
            min: mid - d,
            max: mid + d,
        }
    }
    /// The least value of the shape's support along `n`.
    pub(super) fn lowest(&self, n: V) -> f32 {
        match &self.kind {
            Kind::Empty => f32::INFINITY,
            Kind::Round { radius, half } => {
                self.centre.dot(n) - half * self.axes[1].dot(n).abs() - radius
            }
            _ => self.point(self.support(-n)).dot(n),
        }
    }
    /// A point inside the shape: its centre, or the mean of a hull's vertices.
    pub fn interior(&self) -> V {
        match &self.kind {
            Kind::Hull(h) => {
                let sum = h.vertices.iter().fold(V::ZERO, |s, &v| s + v);
                self.vertex(sum / h.vertices.len() as f32)
            }
            _ => self.centre,
        }
    }
    pub fn reach(&self, centre: V) -> f32 {
        let rounding = match &self.kind {
            Kind::Round { radius, .. } => *radius,
            _ => 0.,
        };
        self.turn(centre) + rounding
    }
    /// The reach of the core about `centre`, from differences so that a far
    /// centre does not round a small offset away.
    pub fn turn(&self, centre: V) -> f32 {
        let d = self.centre - centre;
        let reach = |v| (d + self.vector(v)).length();
        let vertices = match &self.kind {
            Kind::Empty => return 0.,
            Kind::Round { half, .. } => {
                let axis = V::Y * *half;
                return reach(axis).max(reach(-axis));
            }
            Kind::Box(h) if self.axes == [V::X, V::Y, V::Z] => {
                return (maxv(d, -d) + *h).length();
            }
            Kind::Box(h) => {
                return (0..8)
                    .map(|i| {
                        let s = |bit: u32| if i & bit == 0 { -1. } else { 1. };
                        reach(V::new(s(1) * h.x, s(2) * h.y, s(4) * h.z))
                    })
                    .fold(0., f32::max);
            }
            Kind::Hull(h) => &h.vertices,
            Kind::Mesh(m) => &m.vertices,
        };
        vertices.iter().copied().map(reach).fold(0., f32::max)
    }
}
#[derive(Clone, Copy)]
pub(crate) struct Part<'a>(&'a Geometry, usize);
impl Part<'_> {
    pub(crate) fn is_hull(&self) -> bool {
        matches!(self.0.kind, Kind::Hull(_))
    }
    pub(crate) fn is_mesh(&self) -> bool {
        matches!(self.0.kind, Kind::Mesh(_))
    }
    /// A saved feature ordinal of this part as this build names it.
    pub(crate) fn canonical(&self, feature: u32) -> u32 {
        match &self.0.kind {
            Kind::Mesh(m) => m.canonical(self.1, feature),
            _ => feature,
        }
    }

    pub(crate) fn lowest(&self, n: V, origin: V) -> f32 {
        match &self.0.kind {
            Kind::Empty => f32::NEG_INFINITY,
            Kind::Mesh(m) => m.lowest(self.0, self.1, n, origin),
            Kind::Round { radius, half } => {
                (self.0.centre - origin).dot(n) - half * self.0.axes[1].dot(n).abs() - radius
            }
            _ => (self.0.point(self.0.support(-n)) - origin).dot(n),
        }
    }
}
#[derive(Clone, Copy, Default)]
pub(crate) struct Witness {
    pub a: V,
    pub b: V,
    pub feature: [u32; 2],
}
/// Order a patch's few witnesses by insertion, without linking a general sort.
fn insertion_sort(v: &mut [Witness], less: impl Fn(&Witness, &Witness) -> bool) {
    for i in 1..v.len() {
        let mut j = i;
        while j > 0 && less(&v[j], &v[j - 1]) {
            v.swap(j, j - 1);
            j -= 1;
        }
    }
}
fn by_feature(points: &mut [Witness]) {
    insertion_sort(points, |a, b| a.feature < b.feature);
}
#[derive(Default)]
pub(crate) struct Patch {
    pub n: V,
    pub count: usize,
    pub points: [Witness; 4],
    pub degraded: bool,
    pub lower_bound: Option<f32>,
}
impl Patch {
    fn single(n: V, a: V, b: V, feature: [u32; 2]) -> Self {
        let mut out = Self {
            n,
            count: 1,
            ..Self::default()
        };
        out.points[0] = Witness { a, b, feature };
        out
    }
    fn two(n: V, points: [Witness; 2]) -> Self {
        let [a, b] = points;
        let mut out = Self::single(n, a.a, a.b, a.feature);
        out.points[1] = b;
        out.count = 2;
        by_feature(&mut out.points[..2]);
        out
    }
    fn flip(mut self) -> Self {
        self.n = -self.n;
        for p in &mut self.points[..self.count] {
            std::mem::swap(&mut p.a, &mut p.b);
            p.feature.swap(0, 1)
        }
        by_feature(&mut self.points[..self.count]);
        self
    }
    pub fn nearest(&self) -> Option<(f32, Witness)> {
        self.points[..self.count]
            .iter()
            .map(|&p| ((p.b - p.a).dot(self.n), p))
            .min_by(|a, b| norm_zero(a.0).total_cmp(&norm_zero(b.0)))
    }
}
#[derive(Default)]
pub(crate) struct GeoScratch {
    #[cfg(test)]
    pub(crate) iteration_limit: Option<usize>,
    /// Seed: hold a separating edge axis to the face preference too.
    #[cfg(test)]
    pub(crate) handicap_separating: bool,
    /// Bounds a sweep evaluated, region by region for a mesh.
    #[cfg(test)]
    pub(crate) region_visits: u64,
    /// Seed: a mesh sweep visits every region of the cluster, reachable or not.
    #[cfg(test)]
    pub(crate) unbounded_regions_seed: bool,
    /// Seed: a hull sweep advances on the clipped gap alone.
    #[cfg(test)]
    pub(crate) clipped_gap_seed: bool,
    #[cfg(test)]
    pub(crate) hold_turning_seed: bool,
    /// Seed: a mesh capsule span keeps its ends without admission.
    #[cfg(test)]
    pub(crate) span_admission_seed: bool,
    #[cfg(test)]
    pub(crate) single_capsule_seed: bool,
    /// Mesh tree nodes a contact visited, and the triangles it tested.
    #[cfg(test)]
    pub(crate) node_visits: u64,
    #[cfg(test)]
    pub(crate) triangle_tests: u64,
    clip: Vec<V>,
    buffer: Vec<V>,
    points: Vec<Witness>,
    cluster: Vec<Witness>,
}
#[cfg(test)]
impl GeoScratch {
    pub(crate) fn held_bytes(&self) -> usize {
        use crate::work_laws::bytes;
        bytes(&self.clip) + bytes(&self.buffer) + bytes(&self.points) + bytes(&self.cluster)
    }
}
pub(crate) fn contact(a: &Part, b: &Part, last: V, slop: f32, s: &mut GeoScratch) -> Patch {
    let cap = 32;
    #[cfg(test)]
    let cap = s.iteration_limit.unwrap_or(cap);
    let patch = match (&a.0.kind, &b.0.kind) {
        (Kind::Empty, _) | (_, Kind::Empty) | (Kind::Mesh(_), Kind::Mesh(_)) => Patch::default(),
        (Kind::Mesh(m), _) => mesh::contact(a.0, m, a.1, b.0, (last, slop), s),
        (_, Kind::Mesh(m)) => mesh::contact(b.0, m, b.1, a.0, (-last, slop), s).flip(),
        (Kind::Round { .. }, Kind::Round { .. }) => rounded::pair(a.0, b.0, last),
        (Kind::Round { .. }, _) => rounded::against(a.0, b.0, cap),
        (_, Kind::Round { .. }) => rounded::against(b.0, a.0, cap).flip(),
        _ => poly::sat(a.0, b.0, s),
    };
    #[cfg(test)]
    let patch = if s.single_capsule_seed
        && [a.0, b.0]
            .iter()
            .any(|g| matches!(g.kind, Kind::Round { half, .. } if half > 0.))
    {
        Patch {
            count: patch.count.min(1),
            ..patch
        }
    } else {
        patch
    };
    patch
}

pub(crate) fn sweep_patch(a: &Part, b: &Part, (last, slop): (V, f32), s: &mut GeoScratch) -> Patch {
    contact(a, b, last, slop, s)
}

/// For a pair with a mesh cluster, calls `f(n, sigma)` for each region of the
/// cluster the other shape can reach after `travel` more of relative motion,
/// `n` from `a` toward `b`; returns whether the pair has a mesh.
pub(crate) fn sweep_regions(
    a: &Part,
    b: &Part,
    (travel, last, slop): (f32, V, f32),
    witness_eps: Option<f32>,
    s: &mut GeoScratch,
    rank: impl Fn(V, f32, f32) -> f32,
    mut f: impl FnMut(V, f32, f32, Option<Witness>),
) -> bool {
    let reach = |other: &Geometry| {
        #[cfg(test)]
        if s.unbounded_regions_seed {
            return f32::INFINITY;
        }
        other.reach(other.centre) + travel
    };
    match (&a.0.kind, &b.0.kind) {
        (Kind::Mesh(_), Kind::Mesh(_)) => false,
        (Kind::Mesh(m), _) => {
            let reach = reach(b.0);
            m.regions(
                a.0,
                a.1,
                b.0,
                (reach, last, slop),
                witness_eps.map(|eps| (eps, &mut *s)),
                rank,
                f,
            );
            true
        }
        (_, Kind::Mesh(m)) => {
            let reach = reach(a.0);
            m.regions(
                b.0,
                b.1,
                a.0,
                (reach, -last, slop),
                witness_eps.map(|eps| (eps, &mut *s)),
                |n, sigma, eps| rank(-n, sigma, eps),
                |n, sigma, eps, pt| {
                    f(
                        -n,
                        sigma,
                        eps,
                        pt.map(|p| Witness {
                            a: p.b,
                            b: p.a,
                            feature: [p.feature[1], p.feature[0]],
                        }),
                    )
                },
            );
            true
        }
        _ => false,
    }
}
