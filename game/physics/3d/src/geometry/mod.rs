use super::*;
use exact_game_collide::{Collider, Shape};
use exact_game_core::Data;
use exact_game_data::Shared;
use exact_game_spatial::Aabb;
mod clip;
mod mesh;
mod poly;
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
        let kind = if let Some(r) = w.get::<ShapeRef>(e) {
            let table = w.resource::<Shapes3D>();
            match r.table_kind {
                1 => table.hulls.get(r.ordinal as usize).cloned().map(Kind::Hull),
                2 if w.require::<RigidBody3D>(owner).motion_kind == MotionKind::STATIC => table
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
            axes,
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
    pub fn reach(&self, centre: V) -> f32 {
        let d = self.centre - centre;
        match &self.kind {
            Kind::Empty => 0.,
            Kind::Round { half, radius } => {
                (d + V::Y * *half).length().max((d - V::Y * *half).length()) + radius
            }
            Kind::Box(h) => (maxv(d, -d) + *h).length(),
            Kind::Hull(h) => h
                .vertices
                .iter()
                .map(|&v| (d + v).length())
                .fold(0., f32::max),
            Kind::Mesh(m) => m
                .vertices
                .iter()
                .map(|&v| (d + v).length())
                .fold(0., f32::max),
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) struct Part<'a>(&'a Geometry, usize);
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
    clip: Vec<V>,
    buffer: Vec<V>,
    points: Vec<Witness>,
    cluster: Vec<Witness>,
}
pub(crate) fn patch(a: &Part, b: &Part, last: V, s: &mut GeoScratch) -> Patch {
    let cap = 32;
    #[cfg(test)]
    let cap = s.iteration_limit.unwrap_or(cap);
    match (&a.0.kind, &b.0.kind) {
        (Kind::Empty, _) | (_, Kind::Empty) | (Kind::Mesh(_), Kind::Mesh(_)) => Patch::default(),
        (Kind::Mesh(m), _) => mesh::contact(a.0, m, a.1, b.0, s),
        (_, Kind::Mesh(m)) => mesh::contact(b.0, m, b.1, a.0, s).flip(),
        (Kind::Round { .. }, Kind::Round { .. }) => rounded::pair(a.0, b.0, last),
        (Kind::Round { .. }, _) => rounded::against(a.0, b.0, cap),
        (_, Kind::Round { .. }) => rounded::against(b.0, a.0, cap).flip(),
        _ => poly::sat(a.0, b.0, s),
    }
}
