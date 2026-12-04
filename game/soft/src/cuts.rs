//! Procedural cut archetypes (`Cloth`, `Rope`, `Jelly`) and deterministic topology descriptors.

use exact_game_core::data::{encode, Hasher};
use exact_game_core::math::Vec3;
use exact_game_derive::Data;
use exact_game_math::sqrt;

/// Category of a simulated soft body, controlling solver aerodynamics and shader appearance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Data)]
pub enum SoftKind {
    /// Double-sided 2D cloth pennant with structural, shear, bend, and wind lift/drag.
    #[default]
    Cloth = 0,
    /// 1D particle chain rendered as a camera-aligned braided ribbon.
    Rope = 1,
    /// Beveled 3x3x3 tetrahedral lattice with distance cross-braces and signed-volume preservation.
    Jelly = 2,
}

/// Kind of XPBD distance constraint within a body's cut topology.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum EdgeKind {
    #[default]
    Structural = 0,
    Shear = 1,
    Bend = 2,
}

/// A pairwise XPBD distance constraint between two particles in a body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct DistanceConstraint {
    pub a: u16,
    pub b: u16,
    pub rest_len: f32,
    pub compliance: f32,
    pub kind: EdgeKind,
}

/// A tetrahedral signed-volume constraint with strictly positive rest volume `V0 > 0`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct TetConstraint {
    pub indices: [u16; 4],
    pub rest_vol: f32,
    pub compliance: f32,
}

/// A surface triangle connecting three particle vertices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct SoftTriangle {
    pub indices: [u16; 3],
}

/// Immutable topology ("cut") shared by reference across soft bodies of identical shape.
#[derive(Clone, Debug, PartialEq, Data)]
pub struct SoftTopology {
    pub kind: SoftKind,
    #[data(owned)]
    pub rest_positions: Vec<Vec3>,
    #[data(owned)]
    pub inv_masses: Vec<f32>,
    #[data(owned)]
    pub edges: Vec<DistanceConstraint>,
    #[data(owned)]
    pub tets: Vec<TetConstraint>,
    #[data(owned)]
    pub triangles: Vec<[u16; 3]>,
    #[data(owned)]
    pub rope_segments: Vec<[u16; 2]>,
    #[data(owned)]
    pub uvs: Vec<[f32; 2]>,
    #[data(owned)]
    pub border: Vec<f32>,
    #[data(owned)]
    pub default_pins: Vec<u16>,
    pub aero_k: f32,
    pub gravity_scale: f32,
    pub damping: f32,
    pub friction: f32,
    pub particle_radius: f32,
    pub rope_half_width: f32,
    pub still_threshold: f32,
    pub wind_wake_threshold: f32,
    pub digest: u64,
}

impl SoftTopology {
    /// Recomputes and stores the canonical FNV/Sip digest covering all topology data.
    pub fn with_digest(mut self) -> Self {
        self.digest = 0;
        let bytes = encode(&self);
        let mut h = Hasher::new();
        h.bytes(&bytes);
        self.digest = h.finish();
        self
    }

    /// Number of particles in this cut.
    #[inline]
    pub fn particle_count(&self) -> usize {
        self.rest_positions.len()
    }
}

/// Specification for a swallowtail or rectangular silk banner cloth grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BannerSpec {
    pub top_left: Vec3,
    pub top_right: Vec3,
    pub height: f32,
    pub cols: u16,
    pub rows: u16,
    /// Relative depth of the bottom center swallowtail V-notch (`0.0..0.5`).
    pub notch_depth: f32,
    pub color: [f32; 4],
    pub trim_color: [f32; 4],
    pub translucency: f32,
    pub roughness: f32,
    pub aero_k: f32,
    pub gravity_scale: f32,
    pub damping: f32,
    pub friction: f32,
    pub stretch_compliance: f32,
    pub shear_compliance: f32,
    pub bend_compliance: f32,
    pub particle_radius: f32,
    pub still_threshold: f32,
    pub wind_wake_threshold: f32,
}

impl Default for BannerSpec {
    fn default() -> Self {
        Self {
            top_left: Vec3::new(-0.55, 2.8, 0.0),
            top_right: Vec3::new(0.55, 2.8, 0.0),
            height: 2.0,
            cols: 8,
            rows: 12,
            notch_depth: 0.28,
            color: [0.78, 0.09, 0.12, 1.0],
            trim_color: [0.95, 0.74, 0.22, 1.0],
            translucency: 0.78,
            roughness: 0.56,
            aero_k: 4.2,
            gravity_scale: 1.0,
            damping: 1.6,
            friction: 0.4,
            stretch_compliance: 1.5e-5,
            shear_compliance: 8.0e-5,
            bend_compliance: 4.5e-4,
            particle_radius: 0.02,
            still_threshold: 1.0e-3,
            wind_wake_threshold: 0.65,
        }
    }
}

/// Specification for a 1D XPBD rope chain with optional dual or single endpoint pins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RopeSpec {
    pub start: Vec3,
    pub end: Vec3,
    pub segments: u16,
    pub pin_start: bool,
    pub pin_end: bool,
    /// Vertical catenary sag amplitude at rest when pinned at both ends (metres).
    pub sag: f32,
    pub half_width: f32,
    pub color: [f32; 4],
    pub trim_color: [f32; 4],
    pub roughness: f32,
    pub aero_k: f32,
    pub gravity_scale: f32,
    pub damping: f32,
    pub friction: f32,
    pub stretch_compliance: f32,
    pub bend_compliance: f32,
    pub particle_radius: f32,
    pub still_threshold: f32,
    pub wind_wake_threshold: f32,
}

impl Default for RopeSpec {
    fn default() -> Self {
        Self {
            start: Vec3::new(-1.5, 2.6, 0.0),
            end: Vec3::new(1.5, 2.6, 0.0),
            segments: 14,
            pin_start: true,
            pin_end: true,
            sag: 0.35,
            half_width: 0.032,
            color: [0.58, 0.39, 0.19, 1.0],
            trim_color: [0.85, 0.66, 0.32, 1.0],
            roughness: 0.78,
            aero_k: 2.2,
            gravity_scale: 1.0,
            damping: 1.6,
            friction: 0.45,
            stretch_compliance: 1.0e-6,
            bend_compliance: 4.0e-4,
            particle_radius: 0.025,
            still_threshold: 1.0e-3,
            wind_wake_threshold: 0.9,
        }
    }
}

/// Specification for a rounded 3x3x3 volume-preserving gelatinous soft body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JellySpec {
    pub center: Vec3,
    pub half_extent: f32,
    pub color: [f32; 4],
    pub trim_color: [f32; 4],
    pub translucency: f32,
    pub roughness: f32,
    pub gravity_scale: f32,
    pub damping: f32,
    pub friction: f32,
    pub structural_compliance: f32,
    pub diagonal_compliance: f32,
    pub volume_compliance: f32,
    pub particle_radius: f32,
    pub still_threshold: f32,
}

impl Default for JellySpec {
    fn default() -> Self {
        Self {
            center: Vec3::new(0.0, 1.8, 0.0),
            half_extent: 0.36,
            color: [0.16, 0.82, 0.88, 1.0],
            trim_color: [0.55, 0.98, 1.0, 1.0],
            translucency: 0.92,
            roughness: 0.12,
            gravity_scale: 1.0,
            damping: 2.4,
            friction: 0.5,
            structural_compliance: 1.4e-2,
            diagonal_compliance: 2.2e-2,
            volume_compliance: 1.5e-9,
            particle_radius: 0.03,
            still_threshold: 1.2e-3,
        }
    }
}

#[allow(clippy::manual_clamp)]
#[inline]
pub(crate) fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

#[inline]
pub(crate) fn dist_f32(a: Vec3, b: Vec3) -> f32 {
    let d = b - a;
    sqrt(d.dot(d))
}

#[inline]
pub(crate) fn safe_normalize(v: Vec3) -> Vec3 {
    let len = sqrt(v.dot(v));
    if len > 1.0e-12 {
        v / len
    } else {
        Vec3::ZERO
    }
}

/// Computes `6 * signed_volume` for four vertices `(p0, p1, p2, p3)`.
#[inline]
pub fn tet_signed_six_volume(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3) -> f32 {
    (p1 - p0).cross(p2 - p0).dot(p3 - p0)
}

/// Constructs a tetrahedral volume constraint, orienting vertex indices so `rest_vol > 0`.
pub fn orient_tet(positions: &[Vec3], mut indices: [u16; 4], compliance: f32) -> TetConstraint {
    let p0 = positions[indices[0] as usize];
    let p1 = positions[indices[1] as usize];
    let p2 = positions[indices[2] as usize];
    let p3 = positions[indices[3] as usize];
    let mut six_v = tet_signed_six_volume(p0, p1, p2, p3);
    if six_v < 0.0 {
        indices.swap(1, 2);
        six_v = -six_v;
    }
    let rest_vol = six_v / 6.0;
    assert!(
        rest_vol > 1.0e-8 && rest_vol.is_finite(),
        "tetrahedron must have strictly positive rest volume"
    );
    TetConstraint {
        indices,
        rest_vol,
        compliance: compliance.max(1.0e-12),
    }
}

/// Builds a swallowtail or rectangular silk banner cut (`cols x rows`, default `8 x 12`).
pub fn build_banner(spec: &BannerSpec) -> SoftTopology {
    let cols = spec.cols.max(3);
    let rows = spec.rows.max(3);
    let height = spec.height.max(0.1);
    let notch = clamp_f32(spec.notch_depth, 0.0, 0.48);

    let count = usize::from(cols) * usize::from(rows);
    let mut rest_positions = Vec::with_capacity(count);
    let mut inv_masses = Vec::with_capacity(count);
    let mut uvs = Vec::with_capacity(count);
    let mut border = Vec::with_capacity(count);
    let mut default_pins = Vec::with_capacity(usize::from(cols));

    let span = spec.top_right - spec.top_left;
    let width = dist_f32(spec.top_left, spec.top_right).max(0.05);
    let area_approx = width * height * (1.0 - 0.5 * notch);
    let mass_per_particle = (area_approx * 0.45 / count as f32).max(0.01);
    let free_inv_mass = 1.0 / mass_per_particle;

    for r in 0..rows {
        let v = f32::from(r) / f32::from(rows - 1);
        for c in 0..cols {
            let u = f32::from(c) / f32::from(cols - 1);
            let swallowtail = (1.0 - (2.0 * u - 1.0).abs()) * notch * height;
            let drop_y = v * (height - swallowtail);
            let top = spec.top_left + span * u;
            let pos = Vec3::new(top.x, top.y - drop_y, top.z);
            rest_positions.push(pos);
            let is_top = r == 0;
            inv_masses.push(if is_top { 0.0 } else { free_inv_mass });
            if is_top {
                default_pins.push(r * cols + c);
            }
            uvs.push([u, v]);

            let side_edge = clamp_f32((0.15 - u.min(1.0 - u)) / 0.15, 0.0, 1.0);
            let bottom_edge = clamp_f32((v - 0.84) / 0.16, 0.0, 1.0);
            let top_edge = clamp_f32((0.08 - v) / 0.08, 0.0, 1.0);
            border.push(side_edge.max(bottom_edge).max(top_edge));
        }
    }

    let mut edges = Vec::new();
    let idx = |c: u16, r: u16| -> u16 { r * cols + c };
    let mut push_edge = |a: u16, b: u16, kind: EdgeKind, compliance: f32| {
        let len = dist_f32(rest_positions[a as usize], rest_positions[b as usize]).max(1.0e-4);
        edges.push(DistanceConstraint {
            a,
            b,
            rest_len: len,
            compliance,
            kind,
        });
    };

    for r in 0..rows {
        for c in 0..cols {
            if c + 1 < cols {
                push_edge(
                    idx(c, r),
                    idx(c + 1, r),
                    EdgeKind::Structural,
                    spec.stretch_compliance,
                );
            }
            if r + 1 < rows {
                push_edge(
                    idx(c, r),
                    idx(c, r + 1),
                    EdgeKind::Structural,
                    spec.stretch_compliance,
                );
            }
            if c + 1 < cols && r + 1 < rows {
                push_edge(
                    idx(c, r),
                    idx(c + 1, r + 1),
                    EdgeKind::Shear,
                    spec.shear_compliance,
                );
                push_edge(
                    idx(c + 1, r),
                    idx(c, r + 1),
                    EdgeKind::Shear,
                    spec.shear_compliance,
                );
            }
            if c + 2 < cols {
                push_edge(
                    idx(c, r),
                    idx(c + 2, r),
                    EdgeKind::Bend,
                    spec.bend_compliance,
                );
            }
            if r + 2 < rows {
                push_edge(
                    idx(c, r),
                    idx(c, r + 2),
                    EdgeKind::Bend,
                    spec.bend_compliance,
                );
            }
        }
    }

    let mut triangles = Vec::with_capacity((usize::from(cols - 1) * usize::from(rows - 1)) * 2);
    for r in 0..(rows - 1) {
        for c in 0..(cols - 1) {
            let v00 = idx(c, r);
            let v10 = idx(c + 1, r);
            let v01 = idx(c, r + 1);
            let v11 = idx(c + 1, r + 1);
            if ((c + r) & 1) == 0 {
                triangles.push([v00, v01, v11]);
                triangles.push([v00, v11, v10]);
            } else {
                triangles.push([v00, v01, v10]);
                triangles.push([v10, v01, v11]);
            }
        }
    }

    SoftTopology {
        kind: SoftKind::Cloth,
        rest_positions,
        inv_masses,
        edges,
        tets: Vec::new(),
        triangles,
        rope_segments: Vec::new(),
        uvs,
        border,
        default_pins,
        aero_k: spec.aero_k.max(0.0),
        gravity_scale: spec.gravity_scale,
        damping: spec.damping.max(0.0),
        friction: clamp_f32(spec.friction, 0.0, 1.0),
        particle_radius: spec.particle_radius.max(0.002),
        rope_half_width: 0.0,
        still_threshold: spec.still_threshold.max(1.0e-6),
        wind_wake_threshold: spec.wind_wake_threshold.max(0.0),
        digest: 0,
    }
    .with_digest()
}

/// Builds a 1D XPBD rope chain (`segments >= 2`) with stretch and 2-hop bending constraints.
pub fn build_rope(spec: &RopeSpec) -> SoftTopology {
    let segs = spec.segments.max(2);
    let count = usize::from(segs) + 1;
    let mut rest_positions = Vec::with_capacity(count);
    let mut inv_masses = Vec::with_capacity(count);
    let mut uvs = Vec::with_capacity(count);
    let mut border = Vec::with_capacity(count);
    let mut default_pins = Vec::new();

    let span = spec.end - spec.start;
    let chord_len = dist_f32(spec.start, spec.end).max(0.05);
    let sag = if spec.pin_start && spec.pin_end {
        spec.sag.max(0.0)
    } else {
        0.0
    };
    let approx_len = chord_len + sag * 1.4;
    let seg_mass = (approx_len * 0.25 / count as f32).max(0.02);
    let free_inv_mass = 1.0 / seg_mass;

    for i in 0..count {
        let t = i as f32 / segs as f32;
        let drop = if spec.pin_start && spec.pin_end {
            4.0 * t * (1.0 - t) * sag
        } else if !spec.pin_end && spec.pin_start {
            t * sag * 0.5
        } else {
            0.0
        };
        let mut p = spec.start + span * t;
        p.y -= drop;
        rest_positions.push(p);

        let pinned = (i == 0 && spec.pin_start) || (i + 1 == count && spec.pin_end);
        inv_masses.push(if pinned { 0.0 } else { free_inv_mass });
        if pinned {
            default_pins.push(i as u16);
        }
        uvs.push([0.5, t]);
        let end_trim = clamp_f32((0.08 - t.min(1.0 - t)) / 0.08, 0.0, 1.0);
        border.push(end_trim);
    }

    let mut edges = Vec::new();
    let mut rope_segments = Vec::with_capacity(usize::from(segs));
    for i in 0..segs {
        let a = i;
        let b = i + 1;
        rope_segments.push([a, b]);
        let rest_len = dist_f32(rest_positions[a as usize], rest_positions[b as usize]).max(1.0e-4);
        edges.push(DistanceConstraint {
            a,
            b,
            rest_len,
            compliance: spec.stretch_compliance,
            kind: EdgeKind::Structural,
        });
        if i + 2 <= segs {
            let c = i + 2;
            let bend_len =
                dist_f32(rest_positions[a as usize], rest_positions[c as usize]).max(1.0e-4);
            edges.push(DistanceConstraint {
                a,
                b: c,
                rest_len: bend_len,
                compliance: spec.bend_compliance,
                kind: EdgeKind::Bend,
            });
        }
    }

    SoftTopology {
        kind: SoftKind::Rope,
        rest_positions,
        inv_masses,
        edges,
        tets: Vec::new(),
        triangles: Vec::new(),
        rope_segments,
        uvs,
        border,
        default_pins,
        aero_k: spec.aero_k.max(0.0),
        gravity_scale: spec.gravity_scale,
        damping: spec.damping.max(0.0),
        friction: clamp_f32(spec.friction, 0.0, 1.0),
        particle_radius: spec.particle_radius.max(0.004),
        rope_half_width: spec.half_width.max(0.004),
        still_threshold: spec.still_threshold.max(1.0e-6),
        wind_wake_threshold: spec.wind_wake_threshold.max(0.0),
        digest: 0,
    }
    .with_digest()
}

/// Builds a rounded 3x3x3 tetrahedral jelly cushion with 40 positive-volume tetrahedra
/// and complete structural + face/space-diagonal cross-braces inside all 8 sub-cells.
pub fn build_jelly(spec: &JellySpec) -> SoftTopology {
    let half = spec.half_extent.max(0.08);
    let mut rest_positions = Vec::with_capacity(27);
    let mut inv_masses = Vec::with_capacity(27);
    let mut uvs = Vec::with_capacity(27);
    let mut border = Vec::with_capacity(27);

    // 27 particles scaled to form a beveled cushion with positive sub-cell volumes.
    let cube_side = half * 2.0;
    let node_mass = (cube_side * cube_side * cube_side * 45.0 / 27.0).max(0.05);
    let inv_mass = 1.0 / node_mass;
    let scale_ratio = half / 0.36;
    let vol_scale = scale_ratio * scale_ratio * scale_ratio * scale_ratio;

    for iz in 0..3u16 {
        for iy in 0..3u16 {
            for ix in 0..3u16 {
                let dx = f32::from(ix) - 1.0;
                let dy = f32::from(iy) - 1.0;
                let dz = f32::from(iz) - 1.0;
                let manhattan = dx.abs() + dy.abs() + dz.abs();
                let bevel = if manhattan > 2.5 {
                    0.78
                } else if manhattan > 1.5 {
                    0.90
                } else {
                    1.0
                };
                let local = Vec3::new(dx * half * bevel, dy * half * bevel, dz * half * bevel);
                rest_positions.push(local);
                inv_masses.push(inv_mass);
                uvs.push([(f32::from(ix) + 0.5) / 3.0, (f32::from(iz) + 0.5) / 3.0]);
                let edge_highlight = if manhattan > 1.5 { 0.85 } else { 0.15 };
                border.push(edge_highlight);
            }
        }
    }

    let vid = |ix: u16, iy: u16, iz: u16| -> u16 { iz * 9 + iy * 3 + ix };

    // Deduplicated structural, face-diagonal, and space-diagonal edges across every 2x2x2 cell.
    let mut seen_edges = [0u32; 27];
    let mut edges = Vec::with_capacity(158);
    let vol_comp = (spec.volume_compliance * vol_scale).max(1.0e-10);
    let mut tets = Vec::with_capacity(40);

    for cz in 0..2u16 {
        for cy in 0..2u16 {
            for cx in 0..2u16 {
                let c = [
                    vid(cx, cy, cz),
                    vid(cx + 1, cy, cz),
                    vid(cx, cy + 1, cz),
                    vid(cx + 1, cy + 1, cz),
                    vid(cx, cy, cz + 1),
                    vid(cx + 1, cy, cz + 1),
                    vid(cx, cy + 1, cz + 1),
                    vid(cx + 1, cy + 1, cz + 1),
                ];

                // All C(8, 2) = 28 pairs within this sub-cell ensure full internal cross-bracing.
                for i in 0..8usize {
                    for j in (i + 1)..8usize {
                        let a = c[i];
                        let b = c[j];
                        let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                        let bit = 1u32 << hi;
                        if (seen_edges[lo as usize] & bit) == 0 {
                            seen_edges[lo as usize] |= bit;
                            let diff_bits = i ^ j;
                            let is_structural = diff_bits.count_ones() == 1;
                            let kind = if is_structural {
                                EdgeKind::Structural
                            } else if diff_bits.count_ones() == 2 {
                                EdgeKind::Shear
                            } else {
                                EdgeKind::Bend
                            };
                            let compliance = if is_structural {
                                spec.structural_compliance
                            } else {
                                spec.diagonal_compliance
                            };
                            let rest_len =
                                dist_f32(rest_positions[lo as usize], rest_positions[hi as usize])
                                    .max(1.0e-4);
                            edges.push(DistanceConstraint {
                                a: lo,
                                b: hi,
                                rest_len,
                                compliance,
                                kind,
                            });
                        }
                    }
                }

                // 5-tetrahedron decomposition alternating parity so face diagonals match adjacent cells.
                let parity = (cx + cy + cz) & 1;
                let cell_tets = if parity == 0 {
                    [
                        [c[1], c[0], c[3], c[5]],
                        [c[2], c[0], c[6], c[3]],
                        [c[4], c[0], c[5], c[6]],
                        [c[7], c[3], c[6], c[5]],
                        [c[0], c[3], c[5], c[6]],
                    ]
                } else {
                    [
                        [c[0], c[1], c[2], c[4]],
                        [c[3], c[1], c[2], c[7]],
                        [c[5], c[1], c[4], c[7]],
                        [c[6], c[2], c[4], c[7]],
                        [c[1], c[2], c[4], c[7]],
                    ]
                };
                for raw in cell_tets {
                    tets.push(orient_tet(&rest_positions, raw, vol_comp));
                }
            }
        }
    }

    // Build 48 outward-oriented outer surface triangles (6 faces x 4 quads x 2 triangles).
    let mut triangles = Vec::with_capacity(48);
    let mut push_outward_tri = |a: u16, b: u16, c: u16, outward: Vec3| {
        let pa = rest_positions[a as usize];
        let pb = rest_positions[b as usize];
        let pc = rest_positions[c as usize];
        let n = (pb - pa).cross(pc - pa);
        if n.dot(outward) >= 0.0 {
            triangles.push([a, b, c]);
        } else {
            triangles.push([a, c, b]);
        }
    };

    for a in 0..2u16 {
        for b in 0..2u16 {
            // +Z (iz = 2) and -Z (iz = 0)
            let q = [
                vid(a, b, 2),
                vid(a + 1, b, 2),
                vid(a + 1, b + 1, 2),
                vid(a, b + 1, 2),
            ];
            push_outward_tri(q[0], q[1], q[2], Vec3::Z);
            push_outward_tri(q[0], q[2], q[3], Vec3::Z);

            let q = [
                vid(a, b, 0),
                vid(a + 1, b, 0),
                vid(a + 1, b + 1, 0),
                vid(a, b + 1, 0),
            ];
            push_outward_tri(q[0], q[2], q[1], -Vec3::Z);
            push_outward_tri(q[0], q[3], q[2], -Vec3::Z);

            // +Y (iy = 2) and -Y (iy = 0)
            let q = [
                vid(a, 2, b),
                vid(a + 1, 2, b),
                vid(a + 1, 2, b + 1),
                vid(a, 2, b + 1),
            ];
            push_outward_tri(q[0], q[2], q[1], Vec3::Y);
            push_outward_tri(q[0], q[3], q[2], Vec3::Y);

            let q = [
                vid(a, 0, b),
                vid(a + 1, 0, b),
                vid(a + 1, 0, b + 1),
                vid(a, 0, b + 1),
            ];
            push_outward_tri(q[0], q[1], q[2], -Vec3::Y);
            push_outward_tri(q[0], q[2], q[3], -Vec3::Y);

            // +X (ix = 2) and -X (ix = 0)
            let q = [
                vid(2, a, b),
                vid(2, a + 1, b),
                vid(2, a + 1, b + 1),
                vid(2, a, b + 1),
            ];
            push_outward_tri(q[0], q[1], q[2], Vec3::X);
            push_outward_tri(q[0], q[2], q[3], Vec3::X);

            let q = [
                vid(0, a, b),
                vid(0, a + 1, b),
                vid(0, a + 1, b + 1),
                vid(0, a, b + 1),
            ];
            push_outward_tri(q[0], q[2], q[1], -Vec3::X);
            push_outward_tri(q[0], q[3], q[2], -Vec3::X);
        }
    }

    SoftTopology {
        kind: SoftKind::Jelly,
        rest_positions,
        inv_masses,
        edges,
        tets,
        triangles,
        rope_segments: Vec::new(),
        uvs,
        border,
        default_pins: Vec::new(),
        aero_k: 0.0,
        gravity_scale: spec.gravity_scale,
        damping: spec.damping.max(0.0),
        friction: clamp_f32(spec.friction, 0.0, 1.0),
        particle_radius: spec.particle_radius.max(0.005),
        rope_half_width: 0.0,
        still_threshold: spec.still_threshold.max(1.0e-6),
        wind_wake_threshold: 100.0,
        digest: 0,
    }
    .with_digest()
}
