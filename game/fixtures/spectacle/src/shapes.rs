//! Art-directed procedural architectural and prop meshes with vertex-baked AO
//! and PBR materials for all five Spectacle scenes (LLP 1208, zero texture bytes).

use exact_game_3d::{Material, MaterialId, Shape, ShapeId, Solids, Vertex};
use exact_game_core::math::{sin_cos, sqrt, Vec3};
use exact_game_core::Data;
use std::f32::consts::{PI, TAU};

/// Compact deterministic instance key for procedural presentation props.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Slot(pub u16, pub u32);

#[inline]
fn clamp01(x: f32) -> f32 {
    x.max(0.0).min(1.0)
}

#[inline]
fn u8_col(r: f32, g: f32, b: f32) -> [u8; 4] {
    [
        (clamp01(r) * 255.0) as u8,
        (clamp01(g) * 255.0) as u8,
        (clamp01(b) * 255.0) as u8,
        255,
    ]
}

#[inline]
fn shade(base: [f32; 3], factor: f32) -> [u8; 4] {
    u8_col(base[0] * factor, base[1] * factor, base[2] * factor)
}

#[inline]
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = clamp01(t);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
fn norm3(v: Vec3) -> Vec3 {
    let l2 = v.x * v.x + v.y * v.y + v.z * v.z;
    if l2 <= 1e-12 {
        Vec3::Y
    } else {
        v * (1.0 / sqrt(l2))
    }
}

#[allow(clippy::too_many_arguments)]
fn push_quad(
    verts: &mut Vec<Vertex>,
    idx: &mut Vec<u32>,
    p0: Vec3,
    p1: Vec3,
    p2: Vec3,
    p3: Vec3,
    n: Vec3,
    c0: [u8; 4],
    c1: [u8; 4],
    c2: [u8; 4],
    c3: [u8; 4],
) {
    let base = verts.len() as u32;
    verts.push(Vertex::new(p0, n).colour(c0));
    verts.push(Vertex::new(p1, n).colour(c1));
    verts.push(Vertex::new(p2, n).colour(c2));
    verts.push(Vertex::new(p3, n).colour(c3));
    idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Graded box centered at `center` with half-extents `half` and vertical AO shading.
fn append_graded_box(
    verts: &mut Vec<Vertex>,
    idx: &mut Vec<u32>,
    center: Vec3,
    half: Vec3,
    low_col: [f32; 3],
    high_col: [f32; 3],
) {
    let x0 = center.x - half.x;
    let x1 = center.x + half.x;
    let y0 = center.y - half.y;
    let y1 = center.y + half.y;
    let z0 = center.z - half.z;
    let z1 = center.z + half.z;
    let c_lo = u8_col(low_col[0], low_col[1], low_col[2]);
    let c_hi = u8_col(high_col[0], high_col[1], high_col[2]);
    let c_top = shade(high_col, 1.05);
    let c_bot = shade(low_col, 0.72);
    // +Z
    push_quad(
        verts,
        idx,
        Vec3::new(x0, y0, z1),
        Vec3::new(x1, y0, z1),
        Vec3::new(x1, y1, z1),
        Vec3::new(x0, y1, z1),
        Vec3::Z,
        c_lo,
        c_lo,
        c_hi,
        c_hi,
    );
    // -Z
    push_quad(
        verts,
        idx,
        Vec3::new(x1, y0, z0),
        Vec3::new(x0, y0, z0),
        Vec3::new(x0, y1, z0),
        Vec3::new(x1, y1, z0),
        Vec3::new(0.0, 0.0, -1.0),
        c_lo,
        c_lo,
        c_hi,
        c_hi,
    );
    // +X
    push_quad(
        verts,
        idx,
        Vec3::new(x1, y0, z1),
        Vec3::new(x1, y0, z0),
        Vec3::new(x1, y1, z0),
        Vec3::new(x1, y1, z1),
        Vec3::X,
        c_lo,
        c_lo,
        c_hi,
        c_hi,
    );
    // -X
    push_quad(
        verts,
        idx,
        Vec3::new(x0, y0, z0),
        Vec3::new(x0, y0, z1),
        Vec3::new(x0, y1, z1),
        Vec3::new(x0, y1, z0),
        Vec3::new(-1.0, 0.0, 0.0),
        c_lo,
        c_lo,
        c_hi,
        c_hi,
    );
    // +Y
    push_quad(
        verts,
        idx,
        Vec3::new(x0, y1, z1),
        Vec3::new(x1, y1, z1),
        Vec3::new(x1, y1, z0),
        Vec3::new(x0, y1, z0),
        Vec3::Y,
        c_top,
        c_top,
        c_top,
        c_top,
    );
    // -Y
    push_quad(
        verts,
        idx,
        Vec3::new(x0, y0, z0),
        Vec3::new(x1, y0, z0),
        Vec3::new(x1, y0, z1),
        Vec3::new(x0, y0, z1),
        Vec3::new(0.0, -1.0, 0.0),
        c_bot,
        c_bot,
        c_bot,
        c_bot,
    );
}

/// Lathe profile around +Y: `(radius, y, color)` rings from bottom to top.
fn build_lathe(rings: &[(f32, f32, [f32; 3])], segments: u32, close_caps: bool) -> Shape {
    let mut verts = Vec::new();
    let mut idx = Vec::new();
    let n = rings.len();
    for r in 0..n - 1 {
        let (r0, y0, c0) = rings[r];
        let (r1, y1, c1) = rings[r + 1];
        let dy = y1 - y0;
        let dr = r1 - r0;
        let col0 = u8_col(c0[0], c0[1], c0[2]);
        let col1 = u8_col(c1[0], c1[1], c1[2]);
        for s in 0..segments {
            let a0 = TAU * (s as f32) / (segments as f32);
            let a1 = TAU * ((s + 1) as f32) / (segments as f32);
            let (s0, cs0) = sin_cos(a0);
            let (s1, cs1) = sin_cos(a1);
            let p00 = Vec3::new(cs0 * r0, y0, s0 * r0);
            let p10 = Vec3::new(cs1 * r0, y0, s1 * r0);
            let p11 = Vec3::new(cs1 * r1, y1, s1 * r1);
            let p01 = Vec3::new(cs0 * r1, y1, s0 * r1);
            let am = 0.5 * (a0 + a1);
            let (sm, csm) = sin_cos(am);
            let normal = norm3(Vec3::new(csm * dy, -dr, sm * dy));
            // Outward CCW winding when viewed from outside: p00 -> p01 -> p11 -> p10
            push_quad(
                &mut verts, &mut idx, p00, p01, p11, p10, normal, col0, col1, col1, col0,
            );
        }
    }
    if close_caps && n >= 2 {
        let (rb, yb, cb) = rings[0];
        if rb > 1e-4 {
            let center = verts.len() as u32;
            let c = shade(cb, 0.72);
            verts.push(Vertex::new(Vec3::new(0.0, yb, 0.0), Vec3::new(0.0, -1.0, 0.0)).colour(c));
            for s in 0..segments {
                let a = TAU * (s as f32) / (segments as f32);
                let (sa, ca) = sin_cos(a);
                verts.push(
                    Vertex::new(Vec3::new(ca * rb, yb, sa * rb), Vec3::new(0.0, -1.0, 0.0))
                        .colour(c),
                );
            }
            for s in 0..segments {
                let next = (s + 1) % segments;
                idx.extend_from_slice(&[center, center + 1 + s, center + 1 + next]);
            }
        }
        let (rt, yt, ct) = rings[n - 1];
        if rt > 1e-4 {
            let center = verts.len() as u32;
            let c = shade(ct, 1.04);
            verts.push(Vertex::new(Vec3::new(0.0, yt, 0.0), Vec3::Y).colour(c));
            for s in 0..segments {
                let a = TAU * (s as f32) / (segments as f32);
                let (sa, ca) = sin_cos(a);
                verts.push(Vertex::new(Vec3::new(ca * rt, yt, sa * rt), Vec3::Y).colour(c));
            }
            for s in 0..segments {
                let next = (s + 1) % segments;
                idx.extend_from_slice(&[center, center + 1 + next, center + 1 + s]);
            }
        }
    }
    Shape {
        vertices: verts,
        indices: idx,
    }
}

fn make_beveled_unit_cube() -> Shape {
    let mut verts = Vec::new();
    let mut idx = Vec::new();
    append_graded_box(
        &mut verts,
        &mut idx,
        Vec3::ZERO,
        Vec3::splat(0.5),
        [0.74, 0.73, 0.72],
        [1.0, 1.0, 0.98],
    );
    Shape {
        vertices: verts,
        indices: idx,
    }
}

/// Fluted classical column (height = 4.6 m, base at y = 0).
fn make_fluted_column() -> Shape {
    let mut verts = Vec::new();
    let mut idx = Vec::new();
    // Stepped square plinth
    append_graded_box(
        &mut verts,
        &mut idx,
        Vec3::new(0.0, 0.14, 0.0),
        Vec3::new(0.52, 0.14, 0.52),
        [0.64, 0.60, 0.56],
        [0.86, 0.82, 0.78],
    );
    append_graded_box(
        &mut verts,
        &mut idx,
        Vec3::new(0.0, 0.34, 0.0),
        Vec3::new(0.43, 0.08, 0.43),
        [0.72, 0.68, 0.64],
        [0.92, 0.88, 0.84],
    );
    // Fluted 12-sided shaft with subtle entasis taper
    let segs = 12u32;
    let rings: &[(f32, f32, [f32; 3])] = &[
        (0.36, 0.42, [0.74, 0.70, 0.66]),
        (0.33, 1.50, [0.88, 0.85, 0.82]),
        (0.31, 3.00, [0.96, 0.94, 0.91]),
        (0.29, 4.18, [0.92, 0.90, 0.87]),
        (0.37, 4.34, [0.84, 0.81, 0.78]),
    ];
    let shaft = build_lathe(rings, segs, false);
    let base_v = verts.len() as u32;
    verts.extend(shaft.vertices);
    idx.extend(shaft.indices.into_iter().map(|i| i + base_v));
    // Stepped abacus capital
    append_graded_box(
        &mut verts,
        &mut idx,
        Vec3::new(0.0, 4.48, 0.0),
        Vec3::new(0.50, 0.14, 0.50),
        [0.78, 0.74, 0.70],
        [1.0, 0.98, 0.95],
    );
    Shape {
        vertices: verts,
        indices: idx,
    }
}

/// Semicircular masonry arch spanning 2.8 m along X, resting at y = 0, top at y = 1.6 m.
fn make_arch_span() -> Shape {
    let mut verts = Vec::new();
    let mut idx = Vec::new();
    let segs = 10usize;
    let r_in = 1.08f32;
    let r_out = 1.52f32;
    let half_z = 0.44f32;
    for i in 0..segs {
        let a0 = PI * (i as f32) / (segs as f32);
        let a1 = PI * ((i + 1) as f32) / (segs as f32);
        let (s0, c0) = sin_cos(a0);
        let (s1, c1) = sin_cos(a1);
        let x0i = c0 * r_in;
        let y0i = s0 * r_in;
        let x1i = c1 * r_in;
        let y1i = s1 * r_in;
        let x0o = c0 * r_out;
        let y0o = (s0 * r_out).min(r_out);
        let x1o = c1 * r_out;
        let y1o = (s1 * r_out).min(r_out);
        let keystone = if i == segs / 2 || i + 1 == segs / 2 {
            1.06
        } else {
            0.94
        };
        let c_in = shade([0.74, 0.71, 0.68], keystone);
        let c_out = shade([0.98, 0.96, 0.93], keystone);
        // Front (+Z)
        push_quad(
            &mut verts,
            &mut idx,
            Vec3::new(x0i, y0i, half_z),
            Vec3::new(x0o, y0o, half_z),
            Vec3::new(x1o, y1o, half_z),
            Vec3::new(x1i, y1i, half_z),
            Vec3::Z,
            c_in,
            c_out,
            c_out,
            c_in,
        );
        // Back (-Z)
        push_quad(
            &mut verts,
            &mut idx,
            Vec3::new(x1i, y1i, -half_z),
            Vec3::new(x1o, y1o, -half_z),
            Vec3::new(x0o, y0o, -half_z),
            Vec3::new(x0i, y0i, -half_z),
            Vec3::new(0.0, 0.0, -1.0),
            c_in,
            c_out,
            c_out,
            c_in,
        );
        // Inner soffit (darkened for dramatic shadow contrast)
        let am = 0.5 * (a0 + a1);
        let (sm, cm) = sin_cos(am);
        let n_in = norm3(Vec3::new(-cm, -sm, 0.0));
        let c_sof = u8_col(0.56, 0.52, 0.50);
        push_quad(
            &mut verts,
            &mut idx,
            Vec3::new(x0i, y0i, -half_z),
            Vec3::new(x0i, y0i, half_z),
            Vec3::new(x1i, y1i, half_z),
            Vec3::new(x1i, y1i, -half_z),
            n_in,
            c_sof,
            c_sof,
            c_sof,
            c_sof,
        );
        // Outer extrados
        let n_out = norm3(Vec3::new(cm, sm, 0.0));
        push_quad(
            &mut verts,
            &mut idx,
            Vec3::new(x0o, y0o, half_z),
            Vec3::new(x0o, y0o, -half_z),
            Vec3::new(x1o, y1o, -half_z),
            Vec3::new(x1o, y1o, half_z),
            n_out,
            c_out,
            c_out,
            c_out,
            c_out,
        );
    }
    // Flat stone entablature beam capping the arch
    append_graded_box(
        &mut verts,
        &mut idx,
        Vec3::new(0.0, r_out + 0.16, 0.0),
        Vec3::new(1.56, 0.16, half_z + 0.06),
        [0.80, 0.77, 0.74],
        [1.0, 0.99, 0.96],
    );
    Shape {
        vertices: verts,
        indices: idx,
    }
}

/// Ribbed paper lantern with dark bronze caps and glowing ribbed waist.
fn make_ribbed_lantern() -> Shape {
    let rings: &[(f32, f32, [f32; 3])] = &[
        (0.10, -0.44, [0.16, 0.13, 0.12]),
        (0.18, -0.38, [0.22, 0.18, 0.16]),
        (0.30, -0.26, [0.95, 0.90, 0.82]),
        (0.38, -0.08, [1.0, 0.98, 0.92]),
        (0.36, 0.00, [0.88, 0.84, 0.78]),
        (0.38, 0.08, [1.0, 0.98, 0.92]),
        (0.30, 0.26, [0.95, 0.90, 0.82]),
        (0.18, 0.38, [0.22, 0.18, 0.16]),
        (0.10, 0.44, [0.16, 0.13, 0.12]),
    ];
    build_lathe(rings, 10, true)
}

/// Framed wooden cargo crate with recessed panels and dark corner slats (`1.0 m` cube).
fn make_cargo_crate() -> Shape {
    let mut verts = Vec::new();
    let mut idx = Vec::new();
    // Recessed inner core
    append_graded_box(
        &mut verts,
        &mut idx,
        Vec3::ZERO,
        Vec3::splat(0.45),
        [0.54, 0.42, 0.28],
        [0.72, 0.58, 0.40],
    );
    // 12 outer frame rails
    let rail = 0.075f32;
    let span = 0.50f32;
    let off = 0.435f32;
    let lo = [0.74, 0.58, 0.38];
    let hi = [0.94, 0.78, 0.54];
    for &sy in &[-off, off] {
        for &sz in &[-off, off] {
            append_graded_box(
                &mut verts,
                &mut idx,
                Vec3::new(0.0, sy, sz),
                Vec3::new(span, rail, rail),
                lo,
                hi,
            );
        }
        for &sx in &[-off, off] {
            append_graded_box(
                &mut verts,
                &mut idx,
                Vec3::new(sx, sy, 0.0),
                Vec3::new(rail, rail, span),
                lo,
                hi,
            );
        }
    }
    for &sx in &[-off, off] {
        for &sz in &[-off, off] {
            append_graded_box(
                &mut verts,
                &mut idx,
                Vec3::new(sx, 0.0, sz),
                Vec3::new(rail, span, rail),
                lo,
                hi,
            );
        }
    }
    Shape {
        vertices: verts,
        indices: idx,
    }
}

/// Ribbed barrel with recessed iron hoops (radius `0.38 m`, height `1.04 m`, centered at origin).
fn make_striped_barrel() -> Shape {
    let rings: &[(f32, f32, [f32; 3])] = &[
        (0.32, -0.52, [0.58, 0.56, 0.54]),
        (0.35, -0.44, [0.22, 0.22, 0.24]),
        (0.35, -0.36, [0.22, 0.22, 0.24]),
        (0.38, -0.22, [0.88, 0.86, 0.84]),
        (0.40, 0.00, [1.0, 0.98, 0.96]),
        (0.38, 0.22, [0.88, 0.86, 0.84]),
        (0.35, 0.36, [0.22, 0.22, 0.24]),
        (0.35, 0.44, [0.22, 0.22, 0.24]),
        (0.32, 0.52, [0.76, 0.74, 0.72]),
    ];
    build_lathe(rings, 12, true)
}

/// Maritime bell buoy with wide red/white hull and upper tripod cage.
fn make_bell_buoy() -> Shape {
    let rings: &[(f32, f32, [f32; 3])] = &[
        (0.28, -0.50, [0.42, 0.10, 0.09]),
        (0.62, -0.15, [0.86, 0.16, 0.14]),
        (0.68, 0.12, [0.96, 0.22, 0.18]),
        (0.52, 0.26, [0.96, 0.95, 0.92]),
        (0.32, 0.32, [0.92, 0.90, 0.86]),
        (0.22, 1.05, [0.86, 0.18, 0.16]),
        (0.30, 1.15, [0.96, 0.94, 0.90]),
        (0.14, 1.38, [0.25, 0.26, 0.28]),
    ];
    build_lathe(rings, 10, true)
}

/// Classic red-and-white banded headland lighthouse (base at y = 0, height = 11.2 m).
fn make_lighthouse() -> Shape {
    let rings: &[(f32, f32, [f32; 3])] = &[
        (2.10, 0.00, [0.55, 0.54, 0.52]),
        (1.85, 1.20, [0.94, 0.92, 0.88]),
        (1.68, 2.80, [0.96, 0.94, 0.90]),
        (1.62, 2.90, [0.86, 0.18, 0.15]),
        (1.44, 5.20, [0.92, 0.20, 0.16]),
        (1.40, 5.30, [0.96, 0.94, 0.90]),
        (1.22, 7.60, [0.98, 0.96, 0.92]),
        (1.18, 7.70, [0.88, 0.18, 0.15]),
        (1.10, 8.70, [0.92, 0.20, 0.16]),
        (1.45, 8.95, [0.22, 0.24, 0.27]),
        (1.45, 9.25, [0.26, 0.28, 0.32]),
        (0.95, 9.30, [0.92, 0.95, 0.98]),
        (0.95, 10.30, [0.96, 0.98, 1.0]),
        (1.22, 10.40, [0.78, 0.14, 0.12]),
        (0.12, 11.35, [0.88, 0.20, 0.16]),
    ];
    build_lathe(rings, 14, true)
}

/// Sculpted harbor seabed terrain: golden sandy beach & terraced shallow turquoise shoal
/// dropping into a deep cobalt harbor trench (so Beer-Lambert absorption & caustics pop!).
fn make_harbor_seabed() -> Shape {
    let grid = 32usize;
    let half = 34.0f32;
    let mut verts = Vec::with_capacity((grid + 1) * (grid + 1));
    let mut idx = Vec::with_capacity(grid * grid * 6);
    let height_at = |x: f32, z: f32| -> f32 {
        // Sandy headland / shoreline on +Z and -X sides, deep trench toward -Z/+X.
        let beach_z = ((z - 5.0) * 0.28).max(-1.0).min(1.5);
        let headland_dist = sqrt((x + 14.5) * (x + 14.5) + (z + 6.5) * (z + 6.5));
        let headland = (1.0 - (headland_dist / 10.5).min(1.0)) * 4.4;
        let jetty_dist = sqrt((x - 13.0) * (x - 13.0) + (z - 1.5) * (z - 1.5));
        let shoal = (1.0 - (jetty_dist / 9.0).min(1.0)) * 2.2;
        let ripple = 0.14 * sin_cos(x * 0.35 + z * 0.25).0;
        let base = -2.4 + beach_z * 2.2 + headland + shoal + ripple;
        // Drop into deeper cobalt basin on open sea side (-Z)
        let trench = ((-z - 4.0) * 0.22).max(0.0).min(4.2);
        (base - trench).max(-7.2).min(3.4)
    };
    for iz in 0..=grid {
        let vz = -half + (2.0 * half) * (iz as f32) / (grid as f32);
        for ix in 0..=grid {
            let vx = -half + (2.0 * half) * (ix as f32) / (grid as f32);
            let y = height_at(vx, vz);
            let eps = 0.6;
            let hx = height_at(vx + eps, vz) - height_at(vx - eps, vz);
            let hz = height_at(vx, vz + eps) - height_at(vx, vz - eps);
            let n = norm3(Vec3::new(-hx, 2.0 * eps, -hz));
            // Bathymetric color: warm golden sand in shallows/beach -> olive rock -> deep slate
            let col = if y > 0.35 {
                mix3(
                    [0.86, 0.76, 0.54],
                    [0.44, 0.42, 0.39],
                    ((y - 0.35) / 2.2).min(1.0),
                )
            } else if y > -1.8 {
                mix3(
                    [0.94, 0.85, 0.62],
                    [0.48, 0.56, 0.48],
                    ((-y + 0.35) / 2.15).min(1.0),
                )
            } else {
                mix3(
                    [0.44, 0.50, 0.46],
                    [0.14, 0.19, 0.26],
                    ((-y - 1.8) / 4.5).min(1.0),
                )
            };
            verts.push(Vertex::new(Vec3::new(vx, y, vz), n).colour(u8_col(col[0], col[1], col[2])));
        }
    }
    let stride = (grid + 1) as u32;
    for iz in 0..grid as u32 {
        for ix in 0..grid as u32 {
            let a = iz * stride + ix;
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            // +Y upward winding: a -> c -> d, a -> d -> b
            idx.extend_from_slice(&[a, c, d, a, d, b]);
        }
    }
    Shape {
        vertices: verts,
        indices: idx,
    }
}

/// Swept upturned pagoda pavilion roof (square footprint `5.2 m`, height `1.9 m`, base at y = 0).
fn make_pagoda_roof() -> Shape {
    let mut verts = Vec::new();
    let mut idx = Vec::new();
    let tiers: &[(f32, f32, [f32; 3])] = &[
        (3.25, 0.14, [0.16, 0.20, 0.28]),
        (2.85, -0.02, [0.12, 0.15, 0.22]),
        (1.85, 0.72, [0.18, 0.22, 0.30]),
        (0.95, 1.44, [0.22, 0.26, 0.36]),
        (0.18, 1.92, [0.95, 0.74, 0.26]),
    ];
    let roof = build_lathe(tiers, 4, true);
    // Rotate 45 deg so eaves align with X/Z axes cleanly.
    let (s45, c45) = sin_cos(PI * 0.25);
    for v in roof.vertices {
        let rx = v.position.x * c45 - v.position.z * s45;
        let rz = v.position.x * s45 + v.position.z * c45;
        let nx = v.normal.x * c45 - v.normal.z * s45;
        let nz = v.normal.x * s45 + v.normal.z * c45;
        verts.push(
            Vertex::new(
                Vec3::new(rx, v.position.y, rz),
                Vec3::new(nx, v.normal.y, nz),
            )
            .colour(v.colour),
        );
    }
    idx.extend(roof.indices);
    // Crimson timber fascia beam beneath the eaves
    append_graded_box(
        &mut verts,
        &mut idx,
        Vec3::new(0.0, -0.14, 0.0),
        Vec3::new(2.25, 0.14, 2.25),
        [0.64, 0.14, 0.14],
        [0.86, 0.20, 0.18],
    );
    Shape {
        vertices: verts,
        indices: idx,
    }
}

/// Stylized Mediterranean cypress / coastal pine silhouette (height `5.8 m`, base at y = 0).
fn make_cypress_tree() -> Shape {
    let rings: &[(f32, f32, [f32; 3])] = &[
        (0.20, 0.00, [0.34, 0.24, 0.16]),
        (0.16, 1.10, [0.42, 0.30, 0.20]),
        (0.86, 1.30, [0.14, 0.28, 0.17]),
        (0.78, 2.40, [0.18, 0.36, 0.21]),
        (0.58, 3.65, [0.22, 0.42, 0.24]),
        (0.32, 4.80, [0.26, 0.48, 0.26]),
        (0.05, 5.80, [0.32, 0.54, 0.30]),
    ];
    build_lathe(rings, 8, true)
}

/// Sculpted boulder rock for canyon ridges & harbor breakwater.
fn make_boulder() -> Shape {
    let rings: &[(f32, f32, [f32; 3])] = &[
        (0.85, -0.45, [0.44, 0.42, 0.40]),
        (1.08, -0.10, [0.64, 0.60, 0.56]),
        (0.95, 0.35, [0.80, 0.76, 0.72]),
        (0.54, 0.72, [0.92, 0.88, 0.84]),
        (0.10, 0.90, [0.98, 0.95, 0.90]),
    ];
    build_lathe(rings, 7, true)
}

/// Handle table of all shared shapes and materials registered with `Solids`.
#[derive(Clone, Copy, Debug)]
pub struct Kit {
    pub block: ShapeId,
    pub column: ShapeId,
    pub arch: ShapeId,
    pub lantern: ShapeId,
    pub crate_box: ShapeId,
    pub barrel: ShapeId,
    pub buoy: ShapeId,
    pub lighthouse: ShapeId,
    pub seabed: ShapeId,
    pub pagoda_roof: ShapeId,
    pub cypress: ShapeId,
    pub boulder: ShapeId,
    pub sphere: ShapeId,
    pub cit_stone: ShapeId,
    pub cit_roofs: ShapeId,
    pub cit_rock: ShapeId,
    pub cit_land: ShapeId,
    pub cit_peaks: ShapeId,
    pub cit_pines: ShapeId,
    pub cit_falls: ShapeId,
    pub cit_glow: ShapeId,

    pub sandstone: MaterialId,
    pub travertine: MaterialId,
    pub wet_slate: MaterialId,
    pub courtyard_stone: MaterialId,
    pub timber: MaterialId,
    pub dark_iron: MaterialId,
    pub hazard_red: MaterialId,
    pub crimson_lacquer: MaterialId,
    pub gold_bronze: MaterialId,
    pub white_plaster: MaterialId,
    pub seabed_mat: MaterialId,
    pub rock_mat: MaterialId,
    pub foliage_mat: MaterialId,
    pub masonry: MaterialId,
    pub lantern_amber: MaterialId,
    pub lantern_teal: MaterialId,
    pub lantern_magenta: MaterialId,
    pub lantern_sky: MaterialId,
    pub beacon_glow: MaterialId,
    pub fuse_glow: MaterialId,
    pub cit_masonry: MaterialId,
    pub cit_slate: MaterialId,
    pub cit_rock_mat: MaterialId,
    pub cit_far: MaterialId,
    pub cit_needles: MaterialId,
    pub cit_water: MaterialId,
    pub cit_lit: MaterialId,
}

/// Builds the shared `Solids` producer and returns both producer and static [`Kit`] IDs.
pub fn build_solids() -> (Solids, Kit) {
    let mut s = Solids::new();
    s.shadows(
        exact_game_3d::Shadows::new()
            .cascades(2)
            .size(1024)
            .distance(56.0),
    );
    s.lamps();
    s.effects();
    // Every scene's `AtmosphericFog` paints the sky, under smoke and spray.
    s.leave_sky();

    let block = s.shape(make_beveled_unit_cube());
    let column = s.shape(make_fluted_column());
    let arch = s.shape(make_arch_span());
    let lantern = s.shape(make_ribbed_lantern());
    let crate_box = s.shape(make_cargo_crate());
    let barrel = s.shape(make_striped_barrel());
    let buoy = s.shape(make_bell_buoy());
    let lighthouse = s.shape(make_lighthouse());
    let seabed = s.shape(make_harbor_seabed());
    let pagoda_roof = s.shape(make_pagoda_roof());
    let cypress = s.shape(make_cypress_tree());
    let boulder = s.shape(make_boulder());
    let sphere = s.shape(Shape::sphere(0.5, 16));
    let (cit, _) = crate::citadel_mesh::build();
    let cit_stone = s.shape(cit.stone.shape());
    let cit_roofs = s.shape(cit.roofs.shape());
    let cit_rock = s.shape(cit.rock.shape());
    let cit_land = s.shape(cit.land.shape());
    let cit_peaks = s.shape(cit.peaks.shape());
    let cit_pines = s.shape(cit.pines.shape());
    let cit_falls = s.shape(cit.falls.shape());
    let cit_glow = s.shape(cit.glow.shape());

    let sandstone = s.material(Material::new([0.78, 0.65, 0.49]).roughness(0.78));
    let travertine = s.material(Material::new([0.84, 0.80, 0.74]).roughness(0.70));
    let wet_slate = s.material(
        Material::new([0.14, 0.18, 0.24])
            .roughness(0.10)
            .metallic(0.12)
            .clearcoat(0.95),
    );
    let courtyard_stone = s.material(
        Material::new([0.52, 0.49, 0.45])
            .roughness(0.76)
            .grid(2.0, 0.04, 0.18),
    );
    let timber = s.material(Material::new([0.54, 0.36, 0.22]).roughness(0.78));
    let dark_iron = s.material(
        Material::new([0.24, 0.26, 0.30])
            .metallic(0.85)
            .roughness(0.36),
    );
    let hazard_red = s.material(
        Material::new([0.84, 0.16, 0.12])
            .metallic(0.25)
            .roughness(0.38)
            .clearcoat(0.35),
    );
    let crimson_lacquer = s.material(
        Material::new([0.68, 0.12, 0.14])
            .roughness(0.28)
            .clearcoat(0.70),
    );
    let gold_bronze = s.material(
        Material::new([0.92, 0.72, 0.30])
            .metallic(0.88)
            .roughness(0.28),
    );
    let white_plaster = s.material(Material::new([0.90, 0.88, 0.84]).roughness(0.72));
    let seabed_mat = s.material(Material::new([1.0, 1.0, 1.0]).roughness(0.86));
    let rock_mat = s.material(Material::new([0.54, 0.50, 0.46]).roughness(0.88));
    let foliage_mat = s.material(Material::new([0.92, 0.96, 0.90]).roughness(0.76).sway(0.08));
    let masonry = s.material(Material::new([0.74, 0.68, 0.60]).roughness(0.82));

    let lantern_amber = s.material(
        Material::new([1.0, 0.68, 0.22])
            .roughness(0.35)
            .emissive([7.5, 3.2, 0.60])
            .casts(false),
    );
    let lantern_teal = s.material(
        Material::new([0.18, 0.94, 0.88])
            .roughness(0.35)
            .emissive([0.65, 6.4, 5.8])
            .casts(false),
    );
    let lantern_magenta = s.material(
        Material::new([0.98, 0.24, 0.58])
            .roughness(0.35)
            .emissive([7.2, 1.15, 4.2])
            .casts(false),
    );
    let lantern_sky = s.material(
        Material::new([1.0, 0.74, 0.30])
            .roughness(0.35)
            .emissive([8.5, 3.8, 0.95])
            .casts(false),
    );
    let beacon_glow = s.material(
        Material::new([1.0, 0.94, 0.78])
            .roughness(0.2)
            .emissive([12.0, 10.5, 6.2])
            .casts(false),
    );
    let fuse_glow = s.material(
        Material::new([1.0, 0.52, 0.14])
            .roughness(0.3)
            .emissive([10.0, 4.2, 0.75])
            .casts(false),
    );

    let cit_masonry = s.material(
        Material::new([1.0, 1.0, 1.0])
            .roughness(0.84)
            .surface_fx(exact_game_3d::SurfaceEffect::Masonry),
    );
    let cit_slate = s.material(
        Material::new([1.0, 1.0, 1.0])
            .roughness(0.46)
            .clearcoat(0.18)
            .surface_fx(exact_game_3d::SurfaceEffect::Masonry),
    );
    let cit_rock_mat = s.material(Material::new([1.0, 1.0, 1.0]).roughness(0.92));
    let cit_far = s.material(Material::new([1.0, 1.0, 1.0]).roughness(0.9).casts(false));
    let cit_needles = s.material(Material::new([1.0, 1.0, 1.0]).roughness(0.86).sway(0.025));
    let cit_water = s.material(
        Material::new([0.6, 0.7, 0.75])
            .surface_fx(exact_game_3d::SurfaceEffect::Cascade)
            .double_sided(true)
            .casts(false),
    );
    let cit_lit = s.material(
        Material::new([1.0, 0.72, 0.4])
            .roughness(0.4)
            .emissive([6.0, 3.0, 0.9])
            .casts(false),
    );

    let kit = Kit {
        block,
        column,
        arch,
        lantern,
        crate_box,
        barrel,
        buoy,
        lighthouse,
        seabed,
        pagoda_roof,
        cypress,
        boulder,
        sphere,
        cit_stone,
        cit_roofs,
        cit_rock,
        cit_land,
        cit_peaks,
        cit_pines,
        cit_falls,
        cit_glow,
        sandstone,
        travertine,
        wet_slate,
        courtyard_stone,
        timber,
        dark_iron,
        hazard_red,
        crimson_lacquer,
        gold_bronze,
        white_plaster,
        seabed_mat,
        rock_mat,
        foliage_mat,
        masonry,
        lantern_amber,
        lantern_teal,
        lantern_magenta,
        lantern_sky,
        beacon_glow,
        fuse_glow,
        cit_masonry,
        cit_slate,
        cit_rock_mat,
        cit_far,
        cit_needles,
        cit_water,
        cit_lit,
    };
    (s, kit)
}

/// Deterministic static `Kit` matching `build_solids()` registration order.
pub const fn kit_ids() -> Kit {
    Kit {
        block: ShapeId(0),
        column: ShapeId(1),
        arch: ShapeId(2),
        lantern: ShapeId(3),
        crate_box: ShapeId(4),
        barrel: ShapeId(5),
        buoy: ShapeId(6),
        lighthouse: ShapeId(7),
        seabed: ShapeId(8),
        pagoda_roof: ShapeId(9),
        cypress: ShapeId(10),
        boulder: ShapeId(11),
        sphere: ShapeId(12),
        cit_stone: ShapeId(13),
        cit_roofs: ShapeId(14),
        cit_rock: ShapeId(15),
        cit_land: ShapeId(16),
        cit_peaks: ShapeId(17),
        cit_pines: ShapeId(18),
        cit_falls: ShapeId(19),
        cit_glow: ShapeId(20),

        sandstone: MaterialId(0),
        travertine: MaterialId(1),
        wet_slate: MaterialId(2),
        courtyard_stone: MaterialId(3),
        timber: MaterialId(4),
        dark_iron: MaterialId(5),
        hazard_red: MaterialId(6),
        crimson_lacquer: MaterialId(7),
        gold_bronze: MaterialId(8),
        white_plaster: MaterialId(9),
        seabed_mat: MaterialId(10),
        rock_mat: MaterialId(11),
        foliage_mat: MaterialId(12),
        masonry: MaterialId(13),
        lantern_amber: MaterialId(14),
        lantern_teal: MaterialId(15),
        lantern_magenta: MaterialId(16),
        lantern_sky: MaterialId(17),
        beacon_glow: MaterialId(18),
        fuse_glow: MaterialId(19),
        cit_masonry: MaterialId(20),
        cit_slate: MaterialId(21),
        cit_rock_mat: MaterialId(22),
        cit_far: MaterialId(23),
        cit_needles: MaterialId(24),
        cit_water: MaterialId(25),
        cit_lit: MaterialId(26),
    }
}
