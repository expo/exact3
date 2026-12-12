//! The vertex a solid is drawn from, and the primitives a game makes in code.

use exact_game_core::math::{sin_cos, Vec3};
use exact_game_render_core::VertexFormat;
use std::f32::consts::PI;

/// The vertex's layout, version 1: position, normal, colour, at locations 0 to 2.
/// Pictures (LLP 1183.007 L6) append a texture coordinate at location 3 as
/// version 2; nothing before it moves.
pub(crate) const LAYOUT: [VertexFormat; 3] = [
    VertexFormat::Float32x3,
    VertexFormat::Float32x3,
    VertexFormat::Unorm8x4,
];

/// One vertex of a shape.
///
/// It carries a colour, and no texture coordinate yet: a model from a file has
/// vertex colours, and a shape a game computes can colour its faces without a
/// material each. White leaves the material's base colour as it is.
///
/// It is made by [`Vertex::new`], so it can gain a texture coordinate and
/// joints without breaking a game:
///
/// ```no_run
/// use exact_game_3d::Vertex;
/// use exact_game_core::math::Vec3;
/// let corner = Vertex::new(Vec3::ZERO, Vec3::Z).colour([255, 255, 255, 0]);
/// # let _ = corner;
/// ```
///
/// A literal is refused outside this crate:
///
/// ```compile_fail
/// use exact_game_3d::Vertex;
/// use exact_game_core::math::Vec3;
/// let v = Vertex { position: Vec3::ZERO, normal: Vec3::Z, colour: [255; 4] };
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Vertex {
    /// Where it is, in the space of the solid that draws it.
    pub position: Vec3,
    /// Out of the front face, of unit length.
    pub normal: Vec3,
    /// Multiplies the material's base colour, in linear light.
    pub colour: [u8; 4],
}

impl Vertex {
    /// A white vertex: it leaves the material's base colour as it is.
    pub fn new(position: Vec3, normal: Vec3) -> Vertex {
        Vertex {
            position,
            normal,
            colour: [255; 4],
        }
    }

    /// The colour that multiplies the material's base colour, in linear light;
    /// its alpha multiplies the material's.
    pub fn colour(mut self, colour: [u8; 4]) -> Vertex {
        self.colour = colour;
        self
    }
}

/// Geometry as data: vertices, and the indices that draw them as triangles whose
/// fronts are counter-clockwise.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

/// A ring of a shape turned about the y axis: the sine and cosine of its angle
/// from the top, and how far along y it is moved.
type Ring = ((f32, f32), f32);

/// The sine and cosine of pi n / d: exact at each quarter turn, so a pole is one
/// point and the last vertex of a seam is its first.
fn turn(n: u32, d: u32) -> (f32, f32) {
    match (2 * n % d, 2 * n / d % 4) {
        (0, 0) => (0.0, 1.0),
        (0, 1) => (1.0, 0.0),
        (0, 2) => (0.0, -1.0),
        (0, _) => (-1.0, 0.0),
        _ => sin_cos(PI * n as f32 / d as f32),
    }
}

/// The sine and cosine of the angle around the y axis of segment `s` of
/// `segments`; the last is the first.
fn around(s: u32, segments: u32) -> (f32, f32) {
    turn(2 * (s % segments), segments)
}

impl Shape {
    /// A box about the origin, `half` from its centre along each axis.
    ///
    /// # Panics
    /// When a half extent is not positive and finite.
    pub fn cuboid(half: Vec3) -> Shape {
        sizes("a cuboid's half extents", &[half.x, half.y, half.z]);
        let mut shape = Shape::empty();
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        let extent = [half.x, half.y, half.z];
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let (u, v) = (axes[u] * extent[u], axes[v] * extent[v]);
            let normal = axes[axis];
            shape.quad(normal * extent[axis], u, v, normal);
            shape.quad(normal * -extent[axis], v, u, normal * -1.0);
        }
        shape
    }

    /// A square facing up (+y), `half_x` and `half_z` from its centre.
    ///
    /// # Panics
    /// When a half extent is not positive and finite.
    pub fn plane(half_x: f32, half_z: f32) -> Shape {
        sizes("a plane's half extents", &[half_x, half_z]);
        let mut shape = Shape::empty();
        shape.quad(Vec3::ZERO, Vec3::Z * half_z, Vec3::X * half_x, Vec3::Y);
        shape
    }

    /// A sphere about the origin, of `segments` around and half as many from pole
    /// to pole.
    ///
    /// # Panics
    /// When the radius is not positive and finite, or `segments` is not in 3..=256.
    pub fn sphere(radius: f32, segments: u32) -> Shape {
        sizes("a sphere's radius", &[radius]);
        let rings = (segments / 2).max(2);
        let rings: Vec<Ring> = (0..=rings).map(|r| (turn(r, rings), 0.0)).collect();
        Shape::turned(radius, &rings, segments, true)
    }

    /// A cylinder about the y axis, `half_height` above and below the origin,
    /// closed at both ends.
    ///
    /// # Panics
    /// As [`Shape::sphere`], and when `half_height` is not positive and finite.
    pub fn cylinder(radius: f32, half_height: f32, segments: u32) -> Shape {
        sizes(
            "a cylinder's radius and half height",
            &[radius, half_height],
        );
        let side = [((1.0, 0.0), half_height), ((1.0, 0.0), -half_height)];
        let mut shape = Shape::turned(radius, &side, segments, false);
        for (y, normal) in [(half_height, Vec3::Y), (-half_height, Vec3::Y * -1.0)] {
            let centre = shape.vertices.len() as u32;
            shape.push(Vec3::new(0.0, y, 0.0), normal);
            for s in 0..=segments {
                let (sin, cos) = around(s, segments);
                shape.push(Vec3::new(radius * cos, y, radius * sin), normal);
            }
            for s in 0..segments {
                let (a, b) = (centre + 1 + s, centre + 2 + s);
                let triangle = match y > 0.0 {
                    true => [centre, b, a],
                    false => [centre, a, b],
                };
                shape.indices.extend(triangle);
            }
        }
        shape
    }

    /// A capsule about the y axis: a cylinder of `half_height` above and below
    /// the origin, closed by half spheres of its radius.
    ///
    /// # Panics
    /// As [`Shape::cylinder`].
    pub fn capsule(radius: f32, half_height: f32, segments: u32) -> Shape {
        sizes("a capsule's radius and half height", &[radius, half_height]);
        let quarter = (segments / 4).max(1);
        let angle = |r: u32| turn(r, 2 * quarter);
        let mut rings: Vec<Ring> = (0..=quarter).map(|r| (angle(r), half_height)).collect();
        rings.extend((quarter..=2 * quarter).map(|r| (angle(r), -half_height)));
        Shape::turned(radius, &rings, segments, true)
    }

    /// A cone about the y axis, closed at its base (`-half_height`) and meeting
    /// at its apex (`+half_height`).
    ///
    /// # Panics
    /// As [`Shape::cylinder`].
    pub fn cone(radius: f32, half_height: f32, segments: u32) -> Shape {
        sizes("a cone's radius and half height", &[radius, half_height]);
        assert!(
            (3..=256).contains(&segments),
            "a shape is turned in {segments} segments: give from 3 to 256"
        );
        let mut shape = Shape::empty();
        let height = half_height * 2.0;
        let slant = (radius * radius + height * height).sqrt();
        let (ny, nr) = (radius / slant, height / slant);
        // Side triangles: one apex vertex per segment so normals stay smooth around the base.
        for s in 0..segments {
            let (s0, c0) = around(s, segments);
            let (s1, c1) = around(s + 1, segments);
            let (sm, cm) = turn(2 * s + 1, segments);
            let apex = shape.vertices.len() as u32;
            shape.push(
                Vec3::new(0.0, half_height, 0.0),
                Vec3::new(nr * cm, ny, nr * sm),
            );
            shape.push(
                Vec3::new(radius * c0, -half_height, radius * s0),
                Vec3::new(nr * c0, ny, nr * s0),
            );
            shape.push(
                Vec3::new(radius * c1, -half_height, radius * s1),
                Vec3::new(nr * c1, ny, nr * s1),
            );
            shape.indices.extend([apex, apex + 2, apex + 1]);
        }
        // Closed base facing -y.
        let centre = shape.vertices.len() as u32;
        let down = Vec3::new(0.0, -1.0, 0.0);
        shape.push(Vec3::new(0.0, -half_height, 0.0), down);
        for s in 0..=segments {
            let (sin, cos) = around(s, segments);
            shape.push(Vec3::new(radius * cos, -half_height, radius * sin), down);
        }
        for s in 0..segments {
            shape
                .indices
                .extend([centre, centre + 1 + s, centre + 2 + s]);
        }
        shape
    }

    /// A flat ring (annulus) in the xz plane facing up (+y), from `inner` to
    /// `outer` radius.
    ///
    /// # Panics
    /// When `inner` or `outer` is not positive and finite, `inner >= outer`, or
    /// `segments` is not in 3..=256.
    pub fn ring(inner: f32, outer: f32, segments: u32) -> Shape {
        sizes("a ring's inner and outer radii", &[inner, outer]);
        assert!(
            inner < outer,
            "a ring's inner radius ({inner}) must be less than its outer radius ({outer})"
        );
        assert!(
            (3..=256).contains(&segments),
            "a shape is turned in {segments} segments: give from 3 to 256"
        );
        let mut shape = Shape::empty();
        for s in 0..=segments {
            let (sin, cos) = around(s, segments);
            shape.push(Vec3::new(inner * cos, 0.0, inner * sin), Vec3::Y);
            shape.push(Vec3::new(outer * cos, 0.0, outer * sin), Vec3::Y);
        }
        for s in 0..segments {
            let (i0, o0) = (2 * s, 2 * s + 1);
            let (i1, o1) = (2 * s + 2, 2 * s + 3);
            shape.indices.extend([i0, i1, o1, i0, o1, o0]);
        }
        shape
    }

    /// A torus in the xz plane: a tube of radius `minor` swept around a circle
    /// of radius `major`.
    ///
    /// # Panics
    /// When a radius is not positive and finite, or either segment count is not
    /// in 3..=256.
    pub fn torus(major: f32, minor: f32, major_segments: u32, minor_segments: u32) -> Shape {
        sizes("a torus's major and minor radii", &[major, minor]);
        assert!(
            (3..=256).contains(&major_segments) && (3..=256).contains(&minor_segments),
            "a torus's segment counts ({major_segments}, {minor_segments}) must be in 3..=256"
        );
        let mut shape = Shape::empty();
        for i in 0..=major_segments {
            let (su, cu) = around(i, major_segments);
            for j in 0..=minor_segments {
                let (sv, cv) = around(j, minor_segments);
                let normal = Vec3::new(cv * cu, sv, cv * su);
                let position = Vec3::new(
                    (major + minor * cv) * cu,
                    minor * sv,
                    (major + minor * cv) * su,
                );
                shape.push(position, normal);
            }
        }
        let row = minor_segments + 1;
        for i in 0..major_segments {
            for j in 0..minor_segments {
                let (a, b) = (i * row + j, i * row + j + 1);
                let (d, c) = ((i + 1) * row + j, (i + 1) * row + j + 1);
                shape.indices.extend([a, b, c, a, c, d]);
            }
        }
        shape
    }

    pub(crate) fn empty() -> Shape {
        Shape {
            vertices: Vec::new(),
            indices: Vec::new(),
        }
    }

    fn push(&mut self, position: Vec3, normal: Vec3) {
        self.vertices.push(Vertex::new(position, normal));
    }

    /// The four corners `centre ± u ± v`, as two triangles; `u × v` points along
    /// `normal`.
    fn quad(&mut self, centre: Vec3, u: Vec3, v: Vec3, normal: Vec3) {
        let first = self.vertices.len() as u32;
        for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            self.push(centre + u * a + v * b, normal);
        }
        let corners = [0, 1, 2, 0, 2, 3];
        self.indices.extend(corners.map(|corner| first + corner));
    }

    /// Rings turned about the y axis, each joined to the next. `poles`: the first
    /// and the last ring are points, and the triangles that would meet there are
    /// left out.
    fn turned(radius: f32, rings: &[Ring], segments: u32, poles: bool) -> Shape {
        assert!(
            (3..=256).contains(&segments),
            "a shape is turned in {segments} segments: give from 3 to 256"
        );
        let mut shape = Shape::empty();
        for &((sin, cos), lift) in rings {
            for s in 0..=segments {
                let (around, along) = around(s, segments);
                let normal = Vec3::new(sin * along, cos, sin * around);
                shape.push(normal * radius + Vec3::new(0.0, lift, 0.0), normal);
            }
        }
        let row = segments + 1;
        let last = rings.len() as u32 - 2;
        for r in 0..=last {
            for s in 0..segments {
                let (a, d) = (r * row + s, r * row + s + 1);
                let (b, c) = (a + row, d + row);
                if !(poles && r == 0) {
                    shape.indices.extend([a, d, c]);
                }
                if !(poles && r == last) {
                    shape.indices.extend([a, c, b]);
                }
            }
        }
        shape
    }

    /// Each corner's lowest and highest coordinates.
    pub(crate) fn bounds(&self) -> (Vec3, Vec3) {
        let each = |pick: fn(f32, f32) -> f32, from: f32| {
            self.vertices.iter().fold(Vec3::splat(from), |a, v| {
                let b = v.position;
                Vec3::new(pick(a.x, b.x), pick(a.y, b.y), pick(a.z, b.z))
            })
        };
        (each(f32::min, f32::MAX), each(f32::max, f32::MIN))
    }

    /// The vertices as the layout lays them out.
    pub(crate) fn bytes(&self, out: &mut Vec<u8>) {
        for vertex in &self.vertices {
            let (p, n) = (vertex.position, vertex.normal);
            for float in [p.x, p.y, p.z, n.x, n.y, n.z] {
                out.extend(float.to_le_bytes());
            }
            out.extend(vertex.colour);
        }
    }
}

pub(crate) fn sizes(what: &str, values: &[f32]) {
    assert!(
        values.iter().all(|v| v.is_finite() && *v > 0.0),
        "{what}: one is not positive and finite; give positive, finite sizes"
    );
}
