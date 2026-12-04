use super::*;
use exact_game_physics_core::query::geometry::{turn, Convex, Point};

pub(crate) const PLANAR_QUERY: bool = false;

pub(crate) fn cast_shape(w: &World, source: ShapeSource, pose: Pose) -> Result<Convex, StepError> {
    let pose = rigid_pose(pose)?;
    let shape = BodyShape {
        pose,
        ..BodyShape::new(source)
    };
    valid(
        !matches!(source, ShapeSource::Sealed(reference) if reference.table_kind == 2),
        "convex query shape",
    )?;
    let geometry = authored::shape_geometry(w, shape, Motion::Dynamic)?;
    let shape = geometry.query_core(pose);
    valid(
        shape
            .vertices
            .iter()
            .all(|point| point.0.iter().all(|v| v.is_finite())),
        "query shape bounds",
    )?;
    Ok(shape)
}

pub(crate) fn query_leaves(index: &Derived, _: &World, bounds: Aabb, visit: impl FnMut(u32)) {
    index.tree.query(bounds, visit);
}

/// Each closed part of a proxy, placed in binary64 from its body's accepted pose.
pub(crate) fn query_parts(p: &Proxy, bounds: Aabb, mut visit: impl FnMut(Convex)) {
    let geometry = &p.parts;
    if let Kind::Mesh(mesh) = &geometry.kind {
        mesh.query_triangles(geometry, p.body.pose, bounds, |triangle| {
            visit(Convex::spatial(
                Vec::from(triangle),
                [vec![0, 1, 2]],
                vec![[0, 1], [1, 2], [2, 0]],
                false,
            ));
        });
    } else {
        visit(geometry.query_core(p.body.pose));
    }
}

/// The frame of a geometry placed by a pose, in binary64.
pub(crate) struct Frame {
    origin: Point,
    axes: [Point; 3],
}

impl Frame {
    pub(crate) fn new(geometry: &Geometry, at: Pose) -> Self {
        let turned = |v: V| turn(at.rotation, Point::from(v));
        Self {
            origin: Point::from(at.translation) + turned(geometry.centre),
            axes: geometry.axes.map(turned),
        }
    }
    pub(crate) fn place(&self, v: Point) -> Point {
        let [x, y, z] = v.0;
        self.origin + self.axes[0] * x + self.axes[1] * y + self.axes[2] * z
    }
    /// Half of a box's extent along each world axis for local half-widths.
    pub(crate) fn reach(&self, h: Point) -> Point {
        let a = self.axes.map(|axis| Point(axis.0.map(f64::abs)));
        a[0] * h.0[0] + a[1] * h.0[1] + a[2] * h.0[2]
    }
}

impl Geometry {
    fn query_core(&self, at: Pose) -> Convex {
        let frame = Frame::new(self, at);
        if let Kind::Round { radius, half } = self.kind {
            let offset = Point([0., f64::from(half), 0.]);
            let a = frame.place(-offset);
            let vertices = if half == 0. {
                vec![a]
            } else {
                vec![a, frame.place(offset)]
            };
            return Convex::rounded(vertices, radius.into());
        }
        let count = match &self.kind {
            Kind::Hull(hull) => hull.vertices.len(),
            Kind::Box(_) => 8,
            _ => unreachable!("one closed convex shape"),
        };
        let vertices = (0..count)
            .map(|i| frame.place(Point::from(self.local_point(i as u32))))
            .collect();
        let faces =
            (0..self.face_count()).map(|i| self.face(i).iter().map(|&v| v as usize).collect());
        let edges = self
            .edges()
            .iter()
            .map(|&[a, b, _, _]| [a as usize, b as usize])
            .collect();
        Convex::spatial(vertices, faces, edges, true)
    }
}

#[cfg(all(test, debug_assertions))]
pub(crate) fn query_node_visits(index: &Derived) -> Option<u64> {
    Some(index.tree.visits.get())
}

#[cfg(all(test, debug_assertions))]
pub(crate) fn query_grid_work(_: &Derived) -> Option<(u64, u64)> {
    None
}

#[cfg(all(test, debug_assertions))]
pub(crate) fn inject_grid_scan_seed(_: &mut Derived) -> bool {
    false
}
