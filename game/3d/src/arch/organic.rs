//! Organic single-piece [`Shape`] builders: grass tufts, displaced-icosphere
//! boulders, multi-lobe canopies, and parallel-transported 3D ribbons.

use super::{
    check_bounded_positive, check_positive, check_segments, hash3, icosphere, noise3, push_quad,
    push_tri, smooth_normals,
};
use crate::shapes::{Shape, Vertex};
use exact_game_core::math::{Lerp, Vec3, sin_cos, sqrt};
use std::f32::consts::PI;

/// Minimal-rotation parallel transport of `w` from unit tangent `from` to unit `to`.
fn transport_vec(w: Vec3, from: Vec3, to: Vec3) -> Vec3 {
    let c = from.dot(to);
    let v = from.cross(to);
    let vxw = v.cross(w);
    w + vxw + v.cross(vxw) * (1.0 / (1.0 + c))
}

/// Pushes a flat-normal quad only when it has non-degenerate area, deriving its
/// normal from the quad diagonal cross product oriented toward `hint`.
fn push_oriented_quad(shape: &mut Shape, p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, hint: Vec3) {
    let raw = (p2 - p0).cross(p3 - p1);
    let n = if raw.length_squared() > 1e-10 {
        let unit = raw.normalize_or_zero();
        if unit.dot(hint) < 0.0 { -unit } else { unit }
    } else if hint.length_squared() > 1e-10 {
        hint.normalize_or_zero()
    } else {
        return;
    };
    if (p1 - p0).cross(p2 - p0).length_squared() > 1e-12
        || (p2 - p0).cross(p3 - p0).length_squared() > 1e-12
    {
        push_quad(shape, p0, p1, p2, p3, n);
    }
}

/// Pushes a flat-normal triangle only when it has non-degenerate area.
fn push_oriented_tri(shape: &mut Shape, a: Vec3, b: Vec3, c: Vec3, hint: Vec3) {
    let raw = (b - a).cross(c - a);
    if raw.length_squared() <= 1e-12 {
        return;
    }
    let unit = raw.normalize_or_zero();
    let n = if unit.dot(hint) < 0.0 { -unit } else { unit };
    push_tri(shape, a, b, c, n);
}

#[derive(Clone, Copy)]
struct RibbonRing {
    lt: Vec3,
    rt: Vec3,
    rb: Vec3,
    lb: Vec3,
}

impl RibbonRing {
    fn from_frame(center: Vec3, right_off: Vec3, up_off: Vec3) -> Self {
        Self {
            lt: center - right_off + up_off,
            rt: center + right_off + up_off,
            rb: center + right_off - up_off,
            lb: center - right_off - up_off,
        }
    }
}

impl Shape {
    /// A stylized multi-blade grass or foliage tuft with curved tapered blades,
    /// upward-biased soft normals, and baked root-to-tip vertex AO.
    /// Pair with [`crate::Material::sway`] and [`crate::Material::translucency`].
    ///
    /// # Panics
    /// When `blades` is not in `2..=32` or `radius`/`height` are not positive and finite.
    pub fn grass_tuft(blades: u32, radius: f32, height: f32) -> Shape {
        check_segments("a grass tuft's blades", blades, 2, 32);
        check_positive("a grass tuft's dimensions", &[radius, height]);
        let mut shape = Shape {
            vertices: Vec::with_capacity((blades * 10) as usize),
            indices: Vec::with_capacity((blades * 18) as usize),
        };
        let root_col = [118u8, 130, 110, 255];
        let mid_col = [196u8, 208, 188, 255];
        let tip_col = [255u8, 255, 255, 255];

        for i in 0..blades {
            // Golden-angle distribution prevents symmetric star artifacts.
            let angle = i as f32 * 2.399_963_1;
            let (sa, ca) = sin_cos(angle);
            let dir = Vec3::new(ca, 0.0, sa);
            let side = Vec3::new(-sa, 0.0, ca);
            let frac = (i as f32 + 0.5) / blades as f32;
            let r_off = radius * (0.20 + 0.55 * frac);
            let h = height * (0.72 + 0.36 * ((i * 7 % blades) as f32 / blades as f32));
            let w0 = (radius * 0.24).max(0.03);
            let w1 = w0 * 0.55;
            let lean = radius * 0.42;

            let p0 = dir * r_off;
            let p1 = p0 + dir * (lean * 0.45) + Vec3::Y * (h * 0.54);
            let tip = p0 + dir * lean + Vec3::Y * h;

            let n_front = (dir * 0.42 + Vec3::Y * 0.90).normalize_or_zero();
            let n_back = (-dir * 0.42 + Vec3::Y * 0.90).normalize_or_zero();

            for (n, flip) in [(n_front, false), (n_back, true)] {
                let base = shape.vertices.len() as u32;
                let pts = [
                    (p0 - side * w0, root_col),
                    (p0 + side * w0, root_col),
                    (p1 - side * w1, mid_col),
                    (p1 + side * w1, mid_col),
                    (tip, tip_col),
                ];
                for (pos, col) in pts {
                    shape.vertices.push(Vertex::new(pos, n).colour(col));
                }
                if !flip {
                    shape.indices.extend([
                        base,
                        base + 1,
                        base + 3,
                        base,
                        base + 3,
                        base + 2,
                        base + 2,
                        base + 3,
                        base + 4,
                    ]);
                } else {
                    shape.indices.extend([
                        base,
                        base + 3,
                        base + 1,
                        base,
                        base + 2,
                        base + 3,
                        base + 2,
                        base + 4,
                        base + 3,
                    ]);
                }
            }
        }
        shape
    }

    /// A deterministic organic displaced-icosphere boulder bounded in `[0.72, 1.28] * radius`,
    /// with outward counter-clockwise winding and finite unit normals.
    ///
    /// # Panics
    /// When `radius` is not finite in `(0, 1e4]` or `detail` is not in `1..=3`.
    pub fn boulder(radius: f32, detail: u32, seed: u32) -> Shape {
        check_bounded_positive("a boulder's radius", &[radius]);
        check_segments("a boulder's detail", detail, 1, 3);
        let (dirs, tris) = icosphere(detail);
        let positions: Vec<Vec3> = dirs
            .iter()
            .map(|&dir| {
                let n1 = noise3(dir * 1.85, seed);
                let n2 = noise3(
                    dir * 3.7 + Vec3::new(3.1, 7.3, 5.7),
                    seed.wrapping_add(0x517c_c1b7),
                );
                let factor = (1.0 + 0.28 * (0.72 * n1 + 0.28 * n2)).clamp(0.72, 1.28);
                dir * (radius * factor)
            })
            .collect();
        let normals = smooth_normals(&positions, &dirs, &tris);
        let vertices = positions
            .into_iter()
            .zip(normals)
            .map(|(p, n)| Vertex::new(p, n))
            .collect();
        let mut indices = Vec::with_capacity(tris.len() * 3);
        for [a, b, c] in tris {
            indices.extend([a, b, c]);
        }
        Shape { vertices, indices }
    }

    /// A deterministic low-poly organic tree canopy made from `lobes` overlapping displaced
    /// foliage clusters, with upward-biased outward unit normals and interior-to-crown
    /// ambient vertex colour shading.
    ///
    /// # Panics
    /// When `radius` or `height` is not finite in `(0, 1e4]` or `lobes` is not in `3..=8`.
    pub fn canopy(radius: f32, height: f32, lobes: u32, seed: u32) -> Shape {
        check_bounded_positive("a canopy's dimensions", &[radius, height]);
        check_segments("a canopy's lobes", lobes, 3, 8);
        let (unit_dirs, unit_tris) = icosphere(1);
        let mut shape = Shape {
            vertices: Vec::with_capacity(unit_dirs.len() * lobes as usize),
            indices: Vec::with_capacity(unit_tris.len() * 3 * lobes as usize),
        };
        let inner_col = [122u8, 134, 118, 255];
        let crown_col = [255u8, 255, 255, 255];
        let crown_center = Vec3::new(0.0, height * 0.45, 0.0);

        for k in 0..lobes {
            let (center, sx, sy) = if k == 0 {
                (
                    Vec3::new(0.0, height * 0.64, 0.0),
                    radius * 0.66,
                    height * 0.36,
                )
            } else {
                let ring_count = (lobes - 1) as f32;
                let base_angle = (k - 1) as f32 * (2.0 * PI / ring_count);
                let jitter = hash3(k as i32, 1, 0, seed) * 0.32;
                let (sa, ca) = sin_cos(base_angle + jitter);
                let u = |tag: i32| 0.5 + 0.5 * hash3(k as i32, tag, 0, seed);
                let ring_r = radius * (0.36 + 0.14 * u(2));
                let cy = height * (0.42 + 0.14 * u(3));
                (
                    Vec3::new(ca * ring_r, cy, sa * ring_r),
                    radius * (0.44 + 0.10 * u(4)),
                    height * (0.28 + 0.08 * u(5)),
                )
            };
            let lobe_seed = seed.wrapping_add(k.wrapping_mul(0x9e37_79b9));
            let positions: Vec<Vec3> = unit_dirs
                .iter()
                .map(|&d| {
                    let bump = (1.0 + 0.12 * noise3(d * 2.1, lobe_seed)).clamp(0.88, 1.12);
                    center + Vec3::new(d.x * sx * bump, d.y * sy * bump, d.z * sx * bump)
                })
                .collect();
            let geo_normals = smooth_normals(&positions, &unit_dirs, &unit_tris);
            let base = shape.vertices.len() as u32;
            for (pos, gn) in positions.into_iter().zip(geo_normals) {
                // 0.65 > 0.35 guarantees dot(biased, gn) >= 0.30 > 0, preserving outward CCW.
                let n = (gn * 0.65 + Vec3::Y * 0.35).normalize_or_zero();
                let rel = pos - crown_center;
                let r_frac = (sqrt(rel.x * rel.x + rel.z * rel.z) / radius).clamp(0.0, 1.0);
                let dy = ((pos.y - height * 0.30) / (height * 0.65)).clamp(0.0, 1.0);
                let ao =
                    (dy.max(r_frac * 0.65) * 0.85 + r_frac * 0.15 + dy * dy * 0.20).clamp(0.0, 1.0);
                let col = inner_col.lerp(crown_col, ao);
                shape.vertices.push(Vertex::new(pos, n).colour(col));
            }
            for &[a, b, c] in &unit_tris {
                shape.indices.extend([base + a, base + b, base + c]);
            }
        }
        shape
    }

    /// A closed 3D ribbon swept along `points` (`>= 2`) with half-width `half_width` and
    /// vertical `thickness`, using a continuous parallel-transported frame with `(1, 0, 0)`
    /// vertical-tangent fallback and a `2.0 * half_width` miter-bevel corner limit.
    ///
    /// # Panics
    /// When `points.len() < 2`, any coordinate or dimension is non-finite or outside `(0, 1e4]`,
    /// consecutive points are closer than `1e-4`, or a segment reverses (`dot < -0.999`).
    pub fn ribbon(points: &[Vec3], half_width: f32, thickness: f32) -> Shape {
        assert!(points.len() >= 2, "a ribbon needs at least two points");
        check_bounded_positive("a ribbon's dimensions", &[half_width, thickness]);
        assert!(
            points
                .iter()
                .all(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite()),
            "a ribbon's points must all be finite"
        );
        let segs = points.len() - 1;
        let mut dirs = Vec::with_capacity(segs);
        for i in 0..segs {
            let delta = points[i + 1] - points[i];
            let len = sqrt(delta.length_squared());
            assert!(
                len.is_finite() && len >= 1e-4,
                "a ribbon has consecutive duplicate points at segment {i} (distance {len})"
            );
            dirs.push(delta * (1.0 / len));
        }
        for i in 1..segs {
            let dot = dirs[i - 1].dot(dirs[i]);
            assert!(
                dot >= -0.999,
                "a ribbon reverses direction at point {i} (dot = {dot})"
            );
        }

        // Continuous frame per segment with vertical-tangent fallback `(1, 0, 0)`.
        let mut rights = Vec::with_capacity(segs);
        let mut ups = Vec::with_capacity(segs);
        let ref_up = if dirs[0].dot(Vec3::Y).abs() > 0.99 {
            Vec3::X
        } else {
            Vec3::Y
        };
        let r0 = dirs[0].cross(ref_up).normalize_or_zero();
        let u0 = r0.cross(dirs[0]).normalize_or_zero();
        rights.push(r0);
        ups.push(u0);
        for i in 1..segs {
            let mut r = transport_vec(rights[i - 1], dirs[i - 1], dirs[i]);
            r = (r - dirs[i] * r.dot(dirs[i])).normalize_or_zero();
            if r.length_squared() < 0.25 {
                let fallback = if dirs[i].dot(Vec3::Y).abs() > 0.99 {
                    Vec3::X
                } else {
                    Vec3::Y
                };
                r = dirs[i].cross(fallback).normalize_or_zero();
            }
            let u = r.cross(dirs[i]).normalize_or_zero();
            rights.push(r);
            ups.push(u);
        }

        let half_t = thickness * 0.5;
        let mut start_rings = Vec::with_capacity(segs);
        let mut end_rings = Vec::with_capacity(segs);
        start_rings.push(RibbonRing::from_frame(
            points[0],
            rights[0] * half_width,
            ups[0] * half_t,
        ));
        let mut bevels = Vec::new();
        for (j, &pt) in points.iter().enumerate().take(segs).skip(1) {
            let (a, b) = (j - 1, j);
            let dot_ab = dirs[a].dot(dirs[b]).clamp(-1.0, 1.0);
            let cos_half = sqrt(((1.0 + dot_ab) * 0.5).max(0.0));
            let up_sum = ups[a] + ups[b];
            let up_j = if up_sum.length_squared() > 1e-6 {
                up_sum.normalize_or_zero()
            } else {
                ups[a]
            };
            let t_j = (dirs[a] + dirs[b]).normalize_or_zero();
            let mut miter_dir = t_j.cross(up_j).normalize_or_zero();
            if miter_dir.length_squared() < 0.25 {
                miter_dir = (rights[a] + rights[b]).normalize_or_zero();
            }
            if miter_dir.dot(rights[a]) < 0.0 {
                miter_dir = -miter_dir;
            }
            let right_cos = miter_dir
                .dot(rights[a])
                .abs()
                .min(miter_dir.dot(rights[b]).abs());
            let up_cos = up_j.dot(ups[a]).abs().min(up_j.dot(ups[b]).abs());
            if cos_half >= 0.5 && right_cos >= 0.5 && up_cos >= 0.5 {
                let rw = (half_width / right_cos).min(2.0 * half_width);
                let rt = (half_t / up_cos).min(2.0 * half_t);
                let ring = RibbonRing::from_frame(pt, miter_dir * rw, up_j * rt);
                end_rings.push(ring);
                start_rings.push(ring);
            } else {
                let end_a = RibbonRing::from_frame(pt, rights[a] * half_width, ups[a] * half_t);
                let start_b = RibbonRing::from_frame(pt, rights[b] * half_width, ups[b] * half_t);
                end_rings.push(end_a);
                start_rings.push(start_b);
                bevels.push((j, end_a, start_b, up_j));
            }
        }
        end_rings.push(RibbonRing::from_frame(
            points[segs],
            rights[segs - 1] * half_width,
            ups[segs - 1] * half_t,
        ));

        let mut shape = Shape {
            vertices: Vec::with_capacity(segs * 16 + bevels.len() * 12 + 8),
            indices: Vec::with_capacity(segs * 24 + bevels.len() * 18 + 12),
        };
        let first = start_rings[0];
        push_oriented_quad(&mut shape, first.lt, first.lb, first.rb, first.rt, -dirs[0]);
        let last = end_rings[segs - 1];
        push_oriented_quad(
            &mut shape,
            last.lt,
            last.rt,
            last.rb,
            last.lb,
            dirs[segs - 1],
        );

        for i in 0..segs {
            let (s, e) = (start_rings[i], end_rings[i]);
            push_oriented_quad(&mut shape, s.lt, s.rt, e.rt, e.lt, ups[i]);
            push_oriented_quad(&mut shape, s.lb, e.lb, e.rb, s.rb, -ups[i]);
            push_oriented_quad(&mut shape, s.rt, s.rb, e.rb, e.rt, rights[i]);
            push_oriented_quad(&mut shape, s.lt, e.lt, e.lb, s.lb, -rights[i]);
        }

        for (j, end_a, start_b, up_j) in bevels {
            let (a, b) = (j - 1, j);
            let lateral = dirs[b].dot(rights[a]).abs() >= dirs[b].dot(ups[a]).abs();
            if lateral {
                let outer_left = dirs[b].dot(rights[a]) > 0.0;
                let (at, ab) = if outer_left {
                    (end_a.lt, end_a.lb)
                } else {
                    (end_a.rt, end_a.rb)
                };
                let (bt, bb) = if outer_left {
                    (start_b.lt, start_b.lb)
                } else {
                    (start_b.rt, start_b.rb)
                };
                let (it_a, ib_a) = if outer_left {
                    (end_a.rt, end_a.rb)
                } else {
                    (end_a.lt, end_a.lb)
                };
                let (it_b, ib_b) = if outer_left {
                    (start_b.rt, start_b.rb)
                } else {
                    (start_b.lt, start_b.lb)
                };
                let ct = points[j] + up_j * half_t;
                let cb = points[j] - up_j * half_t;
                push_oriented_tri(&mut shape, ct, at, bt, up_j);
                push_oriented_tri(&mut shape, cb, bb, ab, -up_j);
                let out_hint = ((at + bt) * 0.5 - ct).normalize_or_zero();
                push_oriented_quad(&mut shape, ab, bb, bt, at, out_hint);
                push_oriented_quad(&mut shape, ct, cb, ib_a, it_a, dirs[a]);
                push_oriented_quad(&mut shape, ct, it_b, ib_b, cb, -dirs[b]);
            } else {
                let outer_bot = dirs[b].dot(ups[a]) > 0.0;
                let (al, ar) = if outer_bot {
                    (end_a.lb, end_a.rb)
                } else {
                    (end_a.lt, end_a.rt)
                };
                let (bl, br) = if outer_bot {
                    (start_b.lb, start_b.rb)
                } else {
                    (start_b.lt, start_b.rt)
                };
                let cl = points[j] - rights[a] * half_width;
                let cr = points[j] + rights[a] * half_width;
                let out_hint = ((al + bl) * 0.5 - cl).normalize_or_zero();
                push_oriented_quad(&mut shape, al, ar, br, bl, out_hint);
                push_oriented_tri(&mut shape, cl, al, bl, -rights[a]);
                push_oriented_tri(&mut shape, cr, br, ar, rights[a]);
            }
        }

        assert!(
            !shape.indices.is_empty(),
            "ribbon produced no non-degenerate triangles"
        );
        for v in &shape.vertices {
            assert!(
                v.position.x.is_finite()
                    && v.position.y.is_finite()
                    && v.position.z.is_finite()
                    && v.normal.x.is_finite()
                    && v.normal.y.is_finite()
                    && v.normal.z.is_finite(),
                "ribbon emitted non-finite vertex position or normal"
            );
            let nlen = sqrt(v.normal.length_squared());
            assert!(
                (0.998..=1.002).contains(&nlen),
                "ribbon normal length {nlen} outside 0.998..=1.002"
            );
        }
        shape
    }
}
