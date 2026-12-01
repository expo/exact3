//! The normal frame from the source triangle's edges in world space and in UV space.
use exact_game_core::math::{Vec2, Vec3};

pub struct Triangle {
    position: [Vec3; 3],
    uv: [Vec2; 3],
    normal: Vec3,
}

impl Triangle {
    /// The fixture stores six positions, six smooth normals, six UVs, then indices.
    pub fn read(bin: &[u8], triangle: usize) -> Self {
        let indices: [usize; 3] = std::array::from_fn(|i| {
            let at = 192 + 2 * (3 * triangle + i);
            usize::from(u16::from_le_bytes(bin[at..at + 2].try_into().unwrap()))
        });
        let float = |at| f32::from_le_bytes(bin[at..at + 4].try_into().unwrap());
        let vector = |at| Vec3::new(float(at), float(at + 4), float(at + 8));
        Self {
            position: indices.map(|i| vector(12 * i)),
            uv: indices.map(|i| Vec2::new(float(144 + 8 * i), float(148 + 8 * i))),
            // Each of the triangle's vertices has the same authored normal.
            normal: vector(72 + 12 * indices[0]).normalize_or_zero(),
        }
    }

    pub fn mapped_normal(&self, texel: [f32; 3]) -> [f64; 3] {
        let [a, b, c] = self.position;
        let [uv_a, uv_b, uv_c] = self.uv;
        let (ab, ac) = (b - a, c - a);
        let face = ab.cross(ac).z.signum(); // Orthographic view from +Z.
        let (s, t) = (uv_b - uv_a, uv_c - uv_a);
        let det = s.x * t.y - t.x * s.y;
        let n = self.normal;
        let world = if det == 0.0 {
            n
        } else {
            let du = (ab * t.y - ac * s.y) / det;
            let dv = (ac * s.x - ab * t.x) / det;
            let tangent = (du - n * n.dot(du)).normalize_or_zero();
            let cross = n.cross(tangent);
            let bitangent = cross * cross.dot(dv).signum();
            let [x, y, z] = texel.map(|v| 2.0 * v / 255.0 - 1.0);
            (tangent * (0.65 * x) + bitangent * (0.65 * y) + n * z).normalize_or_zero()
        } * face;
        [world.x, world.y, world.z].map(f64::from)
    }
}
