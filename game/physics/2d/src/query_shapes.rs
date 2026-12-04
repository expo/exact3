use super::*;
use exact_game_physics_core::query::geometry::{Convex, Point};

pub(crate) const PLANAR_QUERY: bool = true;

pub(crate) fn cast_shape(w: &World, source: ShapeSource, pose: Pose) -> Result<Convex, StepError> {
    let pose = planar(pose)?;
    let shape = BodyShape {
        pose,
        ..BodyShape::new(source)
    };
    valid(
        !matches!(source, ShapeSource::Sealed(reference) if reference.table_kind == 2),
        "convex query shape",
    )?;
    let geometry = authored::shape_geometry(w, shape, Motion::Dynamic)?;
    let shape = geometry
        .part(0)
        .query_core(pose.translation, body::basis(pose.rotation));
    valid(
        shape
            .vertices
            .iter()
            .all(|point| point.0.iter().all(|v| v.is_finite())),
        "query shape bounds",
    )?;
    Ok(shape)
}

pub(crate) fn query_leaves(
    index: &Derived,
    w: &World,
    bounds: exact_game_spatial::Aabb,
    mut visit: impl FnMut(u32),
) {
    index.grid.query(w, bounds, |entity| visit(entity.index));
}

/// Each part of a proxy, placed in binary64 from its body's accepted pose.
pub(crate) fn query_parts(p: &Proxy, _: exact_game_spatial::Aabb, mut visit: impl FnMut(Convex)) {
    for i in 0..p.parts.len() {
        visit(
            p.parts
                .part(i)
                .query_core(p.body.pose.translation, p.body.rot),
        );
    }
}

impl Hull<'_> {
    /// The part turned by `rot` and then moved to `origin`, in binary64.
    pub(crate) fn query_core(self, origin: Vec3, rot: V) -> Convex {
        let (c, s) = (f64::from(rot.x), f64::from(rot.y));
        let origin = Point::from(Vec3::new(origin.x, origin.y, 0.));
        let vertices = self
            .v
            .iter()
            .map(|&v| {
                let (x, y) = (f64::from(v.x), f64::from(v.y));
                origin + Point([c * x - s * y, s * x + c * y, 0.])
            })
            .collect();
        Convex::planar(vertices, self.radius.into())
    }
}

#[cfg(all(test, debug_assertions))]
pub(crate) fn query_node_visits(_: &Derived) -> Option<u64> {
    None
}

#[cfg(all(test, debug_assertions))]
pub(crate) fn query_grid_work(index: &Derived) -> Option<(u64, u64)> {
    let work = index.grid.work();
    Some((work.cells, work.entries))
}

#[cfg(all(test, debug_assertions))]
pub(crate) fn inject_grid_scan_seed(index: &mut Derived) -> bool {
    index.grid.inject(exact_game_spatial::Seed::QueryScansAll);
    true
}
