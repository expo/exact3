//! An independent depth reading against the authored finite triangles.
use super::{Pose, Shape, Vec3};
fn clip(points: &[Vec3], a: Vec3, b: Vec3) -> Vec<Vec3> {
    let d = b - a;
    let side = |p| d.cross(p - a).y;
    let mut out = Vec::new();
    if let Some(&mut_start) = points.last() {
        let mut start = mut_start;
        for &end in points {
            let (s, e) = (side(start), side(end));
            if (s >= 0.) != (e >= 0.) {
                out.push(start + (end - start) * (s / (s - e)));
            }
            if e >= 0. {
                out.push(end);
            }
            start = end;
        }
    }
    out
}
fn inside(p: Vec3, t: [Vec3; 3]) -> bool {
    (0..3).all(|i| (t[(i + 1) % 3] - t[i]).cross(p - t[i]).y >= -1e-6)
}
fn on_line(p: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let d = b - a;
    if d.length_squared() == 0. {
        a
    } else {
        a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.)
    }
}
fn edges(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> f32 {
    let mut gap = (a - on_line(a, c, d))
        .length()
        .min((b - on_line(b, c, d)).length())
        .min((c - on_line(c, a, b)).length())
        .min((d - on_line(d, a, b)).length());
    let (u, v, r) = (b - a, d - c, a - c);
    let cross = u.cross(v);
    let den = cross.length_squared();
    if den > 0. {
        let s = v.cross(r).dot(cross) / den;
        let t = u.cross(r).dot(cross) / den;
        if (0.0..=1.).contains(&s) && (0.0..=1.).contains(&t) {
            gap = gap.min((a + u * s - c - v * t).length());
        }
    }
    gap
}
fn rounded(core: [Vec3; 2], r: f32, tri: [Vec3; 3], n: Vec3) -> f32 {
    let mut depth = 0f32;
    let [a, b] = core;
    let signed = |p: Vec3| (p - tri[0]).dot(n);
    let mut probes = vec![a, b];
    let (s, e) = (signed(a), signed(b));
    if s * e < 0. {
        probes.push(a + (b - a) * (s / (s - e)));
    }
    // The projected centreline can enter a face with both ends outside it.
    for i in 0..3 {
        let (p, q) = (tri[i], tri[(i + 1) % 3]);
        let line = q - p;
        let sides = [a, b].map(|v| line.cross(v - n * signed(v) - p).dot(n));
        if sides[0] * sides[1] < 0. {
            probes.push(a + (b - a) * (sides[0] / (sides[0] - sides[1])));
        }
        depth = depth.max(r - edges(a, b, p, q));
    }
    for p in probes {
        let d = signed(p);
        if inside(p - n * d, tri) || (d < 0. && inside(p, tri)) {
            depth = depth.max(r - d);
        }
    }
    depth
}
pub(super) fn terrain(shape: Shape, pose: Pose, tris: impl Iterator<Item = [Vec3; 3]>) -> f32 {
    let place = |p| pose.translation + pose.rotation.rotate(p);
    let mut deepest = 0f32;
    for tri in tris {
        let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]).normalize_or_zero();
        match shape {
            Shape::Box { half } => {
                let corners: [Vec3; 8] = std::array::from_fn(|i| {
                    place(Vec3::new(
                        if i & 1 == 0 { -half.x } else { half.x },
                        if i & 2 == 0 { -half.y } else { half.y },
                        if i & 4 == 0 { -half.z } else { half.z },
                    ))
                });
                for face in [
                    [0, 2, 6, 4],
                    [1, 3, 7, 5],
                    [0, 1, 5, 4],
                    [2, 3, 7, 6],
                    [0, 1, 3, 2],
                    [4, 5, 7, 6],
                ] {
                    let mut points = face.map(|i| corners[i]).to_vec();
                    for i in 0..3 {
                        points = clip(&points, tri[i], tri[(i + 1) % 3]);
                    }
                    for p in points {
                        deepest = deepest.max((tri[0] - p).dot(n));
                    }
                }
            }
            Shape::Sphere { radius } => {
                deepest = deepest.max(rounded([pose.translation; 2], radius, tri, n))
            }
            Shape::Capsule {
                radius,
                half_height,
            } => {
                deepest = deepest.max(rounded(
                    [-half_height, half_height].map(|y| place(Vec3::Y * y)),
                    radius,
                    tri,
                    n,
                ))
            }
            _ => unreachable!(),
        }
    }
    deepest
}
