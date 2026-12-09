//! Architectural single-piece [`Shape`] builders: beveled cuboids, wedges,
//! gable roofs, arches, extruded polygons, and revolved lathe profiles.

use super::{check_positive, check_segments, push_quad, push_tri, ring_dir};
use crate::shapes::{Shape, Vertex};
use exact_game_core::math::{Vec3, sin_cos};
use std::f32::consts::PI;

fn signed_area_xz(points: &[[f32; 2]]) -> f32 {
    let mut area = 0.0f32;
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        area += a[0] * b[1] - b[0] * a[1];
    }
    area * 0.5
}

fn cross2(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn point_in_tri(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let c1 = cross2(a, b, p);
    let c2 = cross2(b, c, p);
    let c3 = cross2(c, a, p);
    c1 >= -1e-6 && c2 >= -1e-6 && c3 >= -1e-6
}

/// Ear-clipping triangulation of a simple CCW 2D polygon into vertex index triples.
fn triangulate_ccw(pts: &[[f32; 2]]) -> Vec<[usize; 3]> {
    let mut rem: Vec<usize> = (0..pts.len()).collect();
    let mut tris = Vec::with_capacity(pts.len().saturating_sub(2));
    let mut guard = pts.len() * pts.len() + 4;
    let mut i = 0usize;
    while rem.len() > 3 && guard > 0 {
        guard -= 1;
        let len = rem.len();
        let prev = rem[(i + len - 1) % len];
        let curr = rem[i % len];
        let next = rem[(i + 1) % len];
        let (a, b, c) = (pts[prev], pts[curr], pts[next]);
        if cross2(a, b, c) > 1e-6 {
            let contains_other = rem
                .iter()
                .copied()
                .filter(|&k| k != prev && k != curr && k != next)
                .any(|k| point_in_tri(pts[k], a, b, c));
            if !contains_other {
                tris.push([prev, curr, next]);
                rem.remove(i % len);
                continue;
            }
        }
        i = (i + 1) % len;
    }
    if rem.len() == 3 {
        tris.push([rem[0], rem[1], rem[2]]);
    }
    tris
}

impl Shape {
    /// A closed box with chamfered edges and corners that catch specular highlights.
    ///
    /// # Panics
    /// When `half` or `bevel` is not positive and finite, or `bevel` is not strictly
    /// less than every half extent.
    pub fn beveled_cuboid(half: Vec3, bevel: f32) -> Shape {
        check_positive(
            "a beveled cuboid's extents",
            &[half.x, half.y, half.z, bevel],
        );
        assert!(
            bevel < half.x && bevel < half.y && bevel < half.z,
            "bevel {bevel} must be smaller than every half extent {half:?}"
        );
        let inner = Vec3::new(half.x - bevel, half.y - bevel, half.z - bevel);
        let mut shape = Shape {
            vertices: Vec::with_capacity(96),
            indices: Vec::with_capacity(132),
        };
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        let ext = [half.x, half.y, half.z];
        let inn = [inner.x, inner.y, inner.z];

        // 6 inset flat faces.
        for a in 0..3 {
            let (u, v) = ((a + 1) % 3, (a + 2) % 3);
            let du = axes[u] * inn[u];
            let dv = axes[v] * inn[v];
            for s in [-1.0f32, 1.0] {
                let n = axes[a] * s;
                let c = axes[a] * (ext[a] * s);
                push_quad(
                    &mut shape,
                    c - du - dv,
                    c + du - dv,
                    c + du + dv,
                    c - du + dv,
                    n,
                );
            }
        }

        // 12 chamfered edge bevel quads.
        for (a, b, c) in [(0, 1, 2), (1, 2, 0), (2, 0, 1)] {
            let dc = axes[c] * inn[c];
            for sa in [-1.0f32, 1.0] {
                for sb in [-1.0f32, 1.0] {
                    let n = (axes[a] * sa + axes[b] * sb).normalize_or_zero();
                    let on_a = axes[a] * (ext[a] * sa) + axes[b] * (inn[b] * sb);
                    let on_b = axes[a] * (inn[a] * sa) + axes[b] * (ext[b] * sb);
                    push_quad(&mut shape, on_a - dc, on_b - dc, on_b + dc, on_a + dc, n);
                }
            }
        }

        // 8 chamfered corner triangles.
        for sx in [-1.0f32, 1.0] {
            for sy in [-1.0f32, 1.0] {
                for sz in [-1.0f32, 1.0] {
                    let n = Vec3::new(sx, sy, sz).normalize_or_zero();
                    let px = Vec3::new(sx * half.x, sy * inner.y, sz * inner.z);
                    let py = Vec3::new(sx * inner.x, sy * half.y, sz * inner.z);
                    let pz = Vec3::new(sx * inner.x, sy * inner.y, sz * half.z);
                    push_tri(&mut shape, px, py, pz, n);
                }
            }
        }
        shape
    }

    /// A closed triangular ramp / buttress wedge: full height at `-half.z`,
    /// sloping linearly down to `-half.y` at `+half.z`.
    ///
    /// # Panics
    /// When a half extent is not positive and finite.
    pub fn wedge(half: Vec3) -> Shape {
        check_positive("a wedge's half extents", &[half.x, half.y, half.z]);
        let (hx, hy, hz) = (half.x, half.y, half.z);
        let blb = Vec3::new(-hx, -hy, -hz);
        let brb = Vec3::new(hx, -hy, -hz);
        let flb = Vec3::new(-hx, -hy, hz);
        let frb = Vec3::new(hx, -hy, hz);
        let tlb = Vec3::new(-hx, hy, -hz);
        let trb = Vec3::new(hx, hy, -hz);
        let slope_n = Vec3::new(0.0, hz, hy).normalize_or_zero();

        let mut shape = Shape {
            vertices: Vec::with_capacity(18),
            indices: Vec::with_capacity(24),
        };
        push_quad(&mut shape, blb, brb, frb, flb, -Vec3::Y);
        push_quad(&mut shape, blb, tlb, trb, brb, -Vec3::Z);
        push_quad(&mut shape, tlb, flb, frb, trb, slope_n);
        push_tri(&mut shape, blb, flb, tlb, -Vec3::X);
        push_tri(&mut shape, brb, trb, frb, Vec3::X);
        shape
    }

    /// A pitched architectural gable roof sitting at `y = 0` with ridge at `y = height`,
    /// running along the Z axis, widened and lengthened by `overhang` (`>= 0.0`).
    ///
    /// # Panics
    /// When `half_width`, `height`, or `half_length` is not positive and finite,
    /// or `overhang` is negative or non-finite.
    pub fn gable_roof(half_width: f32, height: f32, half_length: f32, overhang: f32) -> Shape {
        check_positive(
            "a gable roof's dimensions",
            &[half_width, height, half_length],
        );
        assert!(
            overhang.is_finite() && overhang >= 0.0,
            "a gable roof's overhang must be finite and non-negative"
        );
        let w = half_width + overhang;
        let l = half_length + overhang;
        let lb = Vec3::new(-w, 0.0, -l);
        let rb = Vec3::new(w, 0.0, -l);
        let lf = Vec3::new(-w, 0.0, l);
        let rf = Vec3::new(w, 0.0, l);
        let top_b = Vec3::new(0.0, height, -l);
        let top_f = Vec3::new(0.0, height, l);
        let n_left = Vec3::new(-height, w, 0.0).normalize_or_zero();
        let n_right = Vec3::new(height, w, 0.0).normalize_or_zero();

        let mut shape = Shape {
            vertices: Vec::with_capacity(18),
            indices: Vec::with_capacity(24),
        };
        push_quad(&mut shape, lb, rb, rf, lf, -Vec3::Y);
        push_quad(&mut shape, lb, lf, top_f, top_b, n_left);
        push_quad(&mut shape, rb, top_b, top_f, rf, n_right);
        push_tri(&mut shape, lf, rf, top_f, Vec3::Z);
        push_tri(&mut shape, rb, lb, top_b, -Vec3::Z);
        shape
    }

    /// A semicircular architectural arch standing on `y = 0` spanning `span` between
    /// its inner piers, with inner crown at `height`, ring thickness `thickness`,
    /// and Z depth `depth`.
    ///
    /// # Panics
    /// When dimensions are invalid, `height < span * 0.5`, or `segments` is not in `4..=128`.
    pub fn arch(span: f32, height: f32, thickness: f32, depth: f32, segments: u32) -> Shape {
        check_positive("an arch's dimensions", &[span, height, thickness, depth]);
        check_segments("an arch", segments, 4, 128);
        let r_in = span * 0.5;
        assert!(
            height >= r_in,
            "an arch's height ({height}) must be at least half its span ({r_in})"
        );
        let r_out = r_in + thickness;
        let spring = height - r_in;
        let hz = depth * 0.5;
        let mut shape = Shape {
            vertices: Vec::new(),
            indices: Vec::new(),
        };

        // Optional vertical jamb piers from y = 0 up to the springline.
        if spring > 1e-4 {
            for (x0, x1) in [(-r_out, -r_in), (r_in, r_out)] {
                let p = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
                push_quad(
                    &mut shape,
                    p(x0, 0.0, hz),
                    p(x1, 0.0, hz),
                    p(x1, spring, hz),
                    p(x0, spring, hz),
                    Vec3::Z,
                );
                push_quad(
                    &mut shape,
                    p(x1, 0.0, -hz),
                    p(x0, 0.0, -hz),
                    p(x0, spring, -hz),
                    p(x1, spring, -hz),
                    -Vec3::Z,
                );
                push_quad(
                    &mut shape,
                    p(x0, 0.0, -hz),
                    p(x0, 0.0, hz),
                    p(x0, spring, hz),
                    p(x0, spring, -hz),
                    -Vec3::X,
                );
                push_quad(
                    &mut shape,
                    p(x1, 0.0, hz),
                    p(x1, 0.0, -hz),
                    p(x1, spring, -hz),
                    p(x1, spring, hz),
                    Vec3::X,
                );
                push_quad(
                    &mut shape,
                    p(x0, 0.0, -hz),
                    p(x1, 0.0, -hz),
                    p(x1, 0.0, hz),
                    p(x0, 0.0, hz),
                    -Vec3::Y,
                );
            }
        } else {
            for (x0, x1) in [(-r_out, -r_in), (r_in, r_out)] {
                let p = |x: f32, z: f32| Vec3::new(x, 0.0, z);
                push_quad(
                    &mut shape,
                    p(x0, -hz),
                    p(x1, -hz),
                    p(x1, hz),
                    p(x0, hz),
                    -Vec3::Y,
                );
            }
        }

        // Semicircular arch ring from angle = PI (left) down to 0 (right).
        for s in 0..segments {
            let a0 = PI * (1.0 - s as f32 / segments as f32);
            let a1 = PI * (1.0 - (s + 1) as f32 / segments as f32);
            let (s0, c0) = sin_cos(a0);
            let (s1, c1) = sin_cos(a1);
            let in0 = Vec3::new(c0 * r_in, spring + s0 * r_in, 0.0);
            let in1 = Vec3::new(c1 * r_in, spring + s1 * r_in, 0.0);
            let out0 = Vec3::new(c0 * r_out, spring + s0 * r_out, 0.0);
            let out1 = Vec3::new(c1 * r_out, spring + s1 * r_out, 0.0);
            let dz = Vec3::Z * hz;

            // Front (+Z) and back (-Z) arch faces.
            push_quad(
                &mut shape,
                in0 + dz,
                out0 + dz,
                out1 + dz,
                in1 + dz,
                Vec3::Z,
            );
            push_quad(
                &mut shape,
                out0 - dz,
                in0 - dz,
                in1 - dz,
                out1 - dz,
                -Vec3::Z,
            );

            // Smooth curved outer extrados and inner intrados.
            let n0 = Vec3::new(c0, s0, 0.0).normalize_or_zero();
            let n1 = Vec3::new(c1, s1, 0.0).normalize_or_zero();
            let mid_out = (n0 + n1).normalize_or_zero();
            push_quad(
                &mut shape,
                out0 + dz,
                out0 - dz,
                out1 - dz,
                out1 + dz,
                mid_out,
            );
            push_quad(&mut shape, in0 - dz, in0 + dz, in1 + dz, in1 - dz, -mid_out);
        }
        shape
    }

    /// Extrudes a simple 2D polygon in the XZ plane (`>= 3` points) into a closed 3D
    /// prism spanning `-half_height..=+half_height` along Y. Supports convex and
    /// concave polygons and normalizes input winding automatically.
    ///
    /// # Panics
    /// When `points.len() < 3`, any coordinate or `half_height` is invalid, or the
    /// polygon has zero area.
    pub fn extrude_polygon(points: &[[f32; 2]], half_height: f32) -> Shape {
        check_positive("an extruded polygon's half height", &[half_height]);
        assert!(
            points.len() >= 3 && points.iter().all(|p| p[0].is_finite() && p[1].is_finite()),
            "extrude_polygon needs at least three finite 2D points"
        );
        let mut pts: Vec<[f32; 2]> = points.to_vec();
        let area = signed_area_xz(&pts);
        assert!(area.abs() > 1e-6, "extrude_polygon needs non-zero area");
        if area < 0.0 {
            pts.reverse();
        }
        let tris = triangulate_ccw(&pts);
        let mut shape = Shape {
            vertices: Vec::new(),
            indices: Vec::new(),
        };
        let p3 = |p: [f32; 2], y: f32| Vec3::new(p[0], y, p[1]);

        for [i0, i1, i2] in tris {
            push_tri(
                &mut shape,
                p3(pts[i0], half_height),
                p3(pts[i1], half_height),
                p3(pts[i2], half_height),
                Vec3::Y,
            );
            push_tri(
                &mut shape,
                p3(pts[i0], -half_height),
                p3(pts[i2], -half_height),
                p3(pts[i1], -half_height),
                -Vec3::Y,
            );
        }
        for i in 0..pts.len() {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            let dx = b[0] - a[0];
            let dz = b[1] - a[1];
            // For CCW in (x, z), outward normal of edge (dx, dz) is (dz, 0, -dx).
            let side_n = Vec3::new(dz, 0.0, -dx).normalize_or_zero();
            if side_n.length_squared() < 0.5 {
                continue;
            }
            push_quad(
                &mut shape,
                p3(a, -half_height),
                p3(b, -half_height),
                p3(b, half_height),
                p3(a, half_height),
                side_n,
            );
        }
        shape
    }

    /// Revolves a `(radius, y)` 2D silhouette profile (`>= 2` points, ordered bottom
    /// to top) around the Y axis to build vases, pedestals, domes, and finials.
    /// Open endpoints with `radius > 0` are capped cleanly.
    ///
    /// # Panics
    /// When `profile.len() < 2`, any value is non-finite or radius is negative,
    /// or `segments` is not in `3..=128`.
    pub fn lathe(profile: &[[f32; 2]], segments: u32) -> Shape {
        check_segments("a lathe", segments, 3, 128);
        assert!(
            profile.len() >= 2
                && profile
                    .iter()
                    .all(|p| p[0].is_finite() && p[1].is_finite() && p[0] >= 0.0),
            "lathe needs at least two finite (radius >= 0, y) profile points"
        );
        let mut shape = Shape {
            vertices: Vec::new(),
            indices: Vec::new(),
        };

        // Revolve each profile segment as a ring of smooth-normal quads/triangles.
        for seg in 0..profile.len() - 1 {
            let [r0, y0] = profile[seg];
            let [r1, y1] = profile[seg + 1];
            let dr = r1 - r0;
            let dy = y1 - y0;
            let len = exact_game_core::math::sqrt(dr * dr + dy * dy);
            if len < 1e-6 {
                continue;
            }
            // Outward radial/vertical normal for upward-ordered profile: (nr, ny) = (dy, -dr) / len.
            let (nr, ny) = (dy / len, -dr / len);
            let base = shape.vertices.len() as u32;
            for s in 0..=segments {
                let (sn, cs) = ring_dir(s, segments);
                let n = Vec3::new(cs * nr, ny, sn * nr).normalize_or_zero();
                shape
                    .vertices
                    .push(Vertex::new(Vec3::new(cs * r0, y0, sn * r0), n));
                shape
                    .vertices
                    .push(Vertex::new(Vec3::new(cs * r1, y1, sn * r1), n));
            }
            for s in 0..segments {
                let i = base + s * 2;
                let (a0, a1, b0, b1) = (i, i + 1, i + 2, i + 3);
                if r0 > 1e-5 {
                    shape.indices.extend([a0, a1, b0]);
                }
                if r1 > 1e-5 {
                    shape.indices.extend([b0, a1, b1]);
                }
            }
        }

        // Cap open bottom / top rings when their radius is positive.
        let [r_bot, y_bot] = profile[0];
        if r_bot > 1e-5 {
            let center = Vec3::new(0.0, y_bot, 0.0);
            for s in 0..segments {
                let (s0, c0) = ring_dir(s, segments);
                let (s1, c1) = ring_dir(s + 1, segments);
                push_tri(
                    &mut shape,
                    center,
                    Vec3::new(c0 * r_bot, y_bot, s0 * r_bot),
                    Vec3::new(c1 * r_bot, y_bot, s1 * r_bot),
                    -Vec3::Y,
                );
            }
        }
        let [r_top, y_top] = profile[profile.len() - 1];
        if r_top > 1e-5 {
            let center = Vec3::new(0.0, y_top, 0.0);
            for s in 0..segments {
                let (s0, c0) = ring_dir(s, segments);
                let (s1, c1) = ring_dir(s + 1, segments);
                push_tri(
                    &mut shape,
                    center,
                    Vec3::new(c1 * r_top, y_top, s1 * r_top),
                    Vec3::new(c0 * r_top, y_top, s0 * r_top),
                    Vec3::Y,
                );
            }
        }
        assert!(
            !shape.indices.is_empty(),
            "lathe profile produced no triangles"
        );
        shape
    }
}
