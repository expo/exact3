use super::*;

impl Geometry {
    /// The inverse of the actual placed basis in binary64. Expand by the
    /// rounding of a placed binary32 vertex or cluster bound before projecting
    /// the world box. Both cells incident to an exact grid line are included.
    pub(crate) fn local_xz(&self, bound: Aabb, slop: f32) -> [[f64; 2]; 2] {
        let [a, b, c] = self.axes.map(wide::Point::from);
        let det = a.dot(b.cross(c));
        let origin = wide::Point::from(self.centre);
        let min = wide::Point::from(bound.min);
        let max = wide::Point::from(bound.max);
        let Kind::Mesh(m) = &self.kind else {
            unreachable!()
        };
        let extent = array(maxv(maxv(m.hi, -m.lo), V::ZERO))
            .into_iter()
            .map(f64::from)
            .sum::<f64>();
        let error = wide::Point(origin.0.map(|v| {
            f64::from(slop)
                + 16. * f64::from(f32::EPSILON) * (v.abs() + extent)
                + 16. * f64::from(f32::from_bits(1))
        }));
        let centre = (min + max) * 0.5 - origin;
        let half = (max - min) * 0.5 + error;
        [b.cross(c), a.cross(b)].map(|normal| {
            let axis = normal / det;
            let mid = axis.dot(centre);
            let radius = wide::Point(axis.0.map(f64::abs)).dot(half);
            [mid - radius, mid + radius]
        })
    }
}

impl Shapes3D {
    pub(crate) fn indices<I: crate::mesh_windows::Index>(&self) -> Vec<Option<I>> {
        self.meshes.iter().map(|mesh| I::read(mesh)).collect()
    }
}
