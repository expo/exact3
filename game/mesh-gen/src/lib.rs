//! Opt-in multi-part compound procedural 3D mesh composer outputting
//! [`exact_game_3d::Shape`] (`LLP 1228.001` D1, `LLP 1233.000` D4.1).
//!
//! Single-piece [`exact_game_3d::Shape`] constructors (`beveled_cuboid`,
//! `wedge`, `gable_roof`, `arch`, `extrude_polygon`, `lathe`, `heightfield`,
//! `try_heightfield_bounds`, `grass_tuft`, `boulder`, `canopy`, `ribbon`) live
//! in `exact-game-3d`. Use [`MeshBuilder`] to compose multiple positioned,
//! oriented, per-vertex-coloured sub-parts (including existing [`Shape`]s via
//! [`MeshBuilder::add_shape`]) into one validated [`Shape`]. Leaf crate (`0 B`
//! when unused, `P9`). All geometry math uses deterministic
//! `exact_game_core::math` rather than platform `std` trig/rounding.
#![forbid(unsafe_code)]

use exact_game_3d::{Shape, Vertex};
use exact_game_core::math::{atan2, round, sin_cos, sqrt, Quat, Vec3};
use std::f32::consts::TAU;

/// Quantises linear-light RGBA `[0, 1]` channels to `exact_game_3d::Vertex` colour bytes.
pub fn linear_rgba(r: f32, g: f32, b: f32, a: f32) -> [u8; 4] {
    let q = |x: f32| -> u8 { round(x.clamp(0.0, 1.0) * 255.0) as u8 };
    [q(r), q(g), q(b), q(a)]
}

/// Composable builder accumulating vertices and counter-clockwise triangle indices
/// into a validated [`Shape`].
#[derive(Clone, Debug, Default)]
pub struct MeshBuilder {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    error: Option<String>,
}

impl MeshBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    fn fail(&mut self, msg: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(msg.into());
        }
    }

    fn finite_vec3(&mut self, v: Vec3, label: &str) -> bool {
        if v.x.is_finite() && v.y.is_finite() && v.z.is_finite() {
            true
        } else {
            self.fail(format!("{label} contains non-finite coordinates"));
            false
        }
    }

    /// Hard safety ceiling on vertices/indices per builder so malformed counts refuse
    /// cleanly via `finish() -> Err(...)` instead of overflowing `u32` or aborting OOM.
    const MAX_MESH_VERTICES: usize = 4_000_000;
    const MAX_MESH_INDICES: usize = 12_000_000;

    fn reserve_budget(&mut self, add_verts: usize, add_indices: usize, label: &str) -> Option<u32> {
        let base = match u32::try_from(self.vertices.len()) {
            Ok(b) => b,
            Err(_) => {
                self.fail(format!("{label}: vertex count exceeds u32::MAX"));
                return None;
            }
        };
        let total_v = match self.vertices.len().checked_add(add_verts) {
            Some(v) if v <= u32::MAX as usize && v <= Self::MAX_MESH_VERTICES => v,
            _ => {
                self.fail(format!("{label}: vertex count exceeds mesh limit"));
                return None;
            }
        };
        let _ = total_v;
        match self.indices.len().checked_add(add_indices) {
            Some(i) if i <= Self::MAX_MESH_INDICES => {}
            _ => {
                self.fail(format!("{label}: index count exceeds mesh limit"));
                return None;
            }
        }
        Some(base)
    }

    fn push_quad(&mut self, p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, n: Vec3, colour: [u8; 4]) {
        let Some(base) = self.reserve_budget(4, 6, "push_quad") else {
            return;
        };
        for p in [p0, p1, p2, p3] {
            self.vertices.push(Vertex::new(p, n).colour(colour));
        }
        self.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    fn push_tri(&mut self, p0: Vec3, p1: Vec3, p2: Vec3, n: Vec3, colour: [u8; 4]) {
        let Some(base) = self.reserve_budget(3, 3, "push_tri") else {
            return;
        };
        for p in [p0, p1, p2] {
            self.vertices.push(Vertex::new(p, n).colour(colour));
        }
        self.indices.extend([base, base + 1, base + 2]);
    }

    /// Appends an existing [`exact_game_3d::Shape`] transformed by `offset` and
    /// `rot`, modulating vertex colour in linear RGBA (`LLP 1233.000` D4.1).
    ///
    /// Preserves baked vertex ambient occlusion on organic primitives (such as
    /// `Shape::grass_tuft` and `Shape::canopy`) while applying `colour` directly
    /// to white `[255; 4]` primitives. Refuses non-finite offsets, non-finite or
    /// zero quaternions, incomplete/out-of-bounds indices, and `u32` overflow
    /// without mutating builder state.
    pub fn add_shape(
        &mut self,
        shape: &Shape,
        offset: Vec3,
        rot: Quat,
        colour: [u8; 4],
    ) -> &mut Self {
        if !self.finite_vec3(offset, "shape offset") {
            return self;
        }
        let rot_finite =
            rot.x.is_finite() && rot.y.is_finite() && rot.z.is_finite() && rot.w.is_finite();
        let norm2 = rot.dot(rot);
        if !rot_finite || !norm2.is_finite() || norm2 <= 0.0 {
            self.fail("shape rotation quaternion must be finite and non-zero");
            return self;
        }
        if !shape.indices.len().is_multiple_of(3) {
            self.fail("shape indices must form complete triangles");
            return self;
        }
        let shape_verts = shape.vertices.len();
        if shape
            .indices
            .iter()
            .any(|&idx| (idx as usize) >= shape_verts)
        {
            self.fail("shape contains out-of-bounds vertex index");
            return self;
        }
        let Ok(base) = u32::try_from(self.vertices.len()) else {
            self.fail("mesh vertex count exceeds u32::MAX");
            return self;
        };
        match self.vertices.len().checked_add(shape_verts) {
            Some(total) if total <= u32::MAX as usize => {}
            _ => {
                self.fail("mesh vertex count exceeds u32::MAX");
                return self;
            }
        }
        let mut rebased = Vec::with_capacity(shape.indices.len());
        for &idx in &shape.indices {
            let Some(mapped) = base.checked_add(idx) else {
                self.fail("shape index rebasing overflowed u32");
                return self;
            };
            rebased.push(mapped);
        }
        let rot = rot.normalize();
        self.vertices.reserve(shape_verts);
        for v in &shape.vertices {
            let pos = offset + rot.rotate(v.position);
            let n = rot.rotate(v.normal).normalize_or_zero();
            let modulated = std::array::from_fn(|i| {
                ((u16::from(v.colour[i]) * u16::from(colour[i]) + 127) / 255) as u8
            });
            self.vertices.push(Vertex::new(pos, n).colour(modulated));
        }
        self.indices.extend(rebased);
        self
    }

    /// Appends an axis-aligned box centred at `center` with positive `half_extents`.
    pub fn add_box(&mut self, center: Vec3, half_extents: Vec3, colour: [u8; 4]) -> &mut Self {
        self.add_oriented_box(center, half_extents, 0.0, 0.0, 0.0, colour)
    }

    /// Appends an oriented box with sharp per-face unit normals (`yaw` around Y,
    /// `pitch` around X, `roll` around Z, in radians).
    pub fn add_oriented_box(
        &mut self,
        center: Vec3,
        half_extents: Vec3,
        yaw: f32,
        pitch: f32,
        roll: f32,
        colour: [u8; 4],
    ) -> &mut Self {
        if !self.finite_vec3(center, "box center")
            || !self.finite_vec3(half_extents, "box half_extents")
        {
            return self;
        }
        if !(yaw.is_finite() && pitch.is_finite() && roll.is_finite()) {
            self.fail("box rotation angles must be finite");
            return self;
        }
        if half_extents.x <= 0.0 || half_extents.y <= 0.0 || half_extents.z <= 0.0 {
            self.fail("box half_extents must be strictly positive");
            return self;
        }
        let rot = Quat::from_axis_angle(Vec3::Y, yaw)
            * Quat::from_axis_angle(Vec3::X, pitch)
            * Quat::from_axis_angle(Vec3::Z, roll);
        let xf = |p: Vec3| center + rot.rotate(p);
        let hx = half_extents.x;
        let hy = half_extents.y;
        let hz = half_extents.z;
        let faces: [([Vec3; 4], Vec3); 6] = [
            // +X
            (
                [
                    Vec3::new(hx, -hy, hz),
                    Vec3::new(hx, -hy, -hz),
                    Vec3::new(hx, hy, -hz),
                    Vec3::new(hx, hy, hz),
                ],
                Vec3::X,
            ),
            // -X
            (
                [
                    Vec3::new(-hx, -hy, -hz),
                    Vec3::new(-hx, -hy, hz),
                    Vec3::new(-hx, hy, hz),
                    Vec3::new(-hx, hy, -hz),
                ],
                -Vec3::X,
            ),
            // +Y
            (
                [
                    Vec3::new(-hx, hy, hz),
                    Vec3::new(hx, hy, hz),
                    Vec3::new(hx, hy, -hz),
                    Vec3::new(-hx, hy, -hz),
                ],
                Vec3::Y,
            ),
            // -Y
            (
                [
                    Vec3::new(-hx, -hy, -hz),
                    Vec3::new(hx, -hy, -hz),
                    Vec3::new(hx, -hy, hz),
                    Vec3::new(-hx, -hy, hz),
                ],
                -Vec3::Y,
            ),
            // +Z
            (
                [
                    Vec3::new(-hx, -hy, hz),
                    Vec3::new(hx, -hy, hz),
                    Vec3::new(hx, hy, hz),
                    Vec3::new(-hx, hy, hz),
                ],
                Vec3::Z,
            ),
            // -Z
            (
                [
                    Vec3::new(hx, -hy, -hz),
                    Vec3::new(-hx, -hy, -hz),
                    Vec3::new(-hx, hy, -hz),
                    Vec3::new(hx, hy, -hz),
                ],
                -Vec3::Z,
            ),
        ];
        for (c, n) in faces {
            let rn = rot.rotate(n).normalize_or_zero();
            self.push_quad(xf(c[0]), xf(c[1]), xf(c[2]), xf(c[3]), rn, colour);
        }
        self
    }

    /// Appends a pitched gabled roof whose base lies in the plane `y = center.y`,
    /// ridge runs along X (spanning `width + 2*overhang`) and eaves span Z
    /// (`depth + 2*overhang`). Includes both pitched slopes, eaves soffit, and
    /// triangular gable infill walls.
    pub fn add_gabled_roof(
        &mut self,
        center: Vec3,
        width: f32,
        depth: f32,
        ridge_height: f32,
        overhang: f32,
        colour: [u8; 4],
    ) -> &mut Self {
        if !self.finite_vec3(center, "gabled roof center")
            || !(width.is_finite()
                && depth.is_finite()
                && ridge_height.is_finite()
                && overhang.is_finite())
        {
            self.fail("gabled roof parameters must be finite");
            return self;
        }
        if width <= 0.0 || depth <= 0.0 || ridge_height <= 0.0 || overhang < 0.0 {
            self.fail("gabled roof dimensions must be positive");
            return self;
        }
        let hx = width * 0.5 + overhang;
        let hz = depth * 0.5 + overhang;
        let y0 = center.y;
        let y1 = center.y + ridge_height;
        let lx = center.x - hx;
        let rx = center.x + hx;
        let fz = center.z + hz;
        let bz = center.z - hz;

        let n_front = Vec3::new(0.0, hz, ridge_height).normalize_or_zero();
        let n_back = Vec3::new(0.0, hz, -ridge_height).normalize_or_zero();

        // Front slope (+Z)
        self.push_quad(
            Vec3::new(lx, y0, fz),
            Vec3::new(rx, y0, fz),
            Vec3::new(rx, y1, center.z),
            Vec3::new(lx, y1, center.z),
            n_front,
            colour,
        );
        // Back slope (-Z)
        self.push_quad(
            Vec3::new(rx, y0, bz),
            Vec3::new(lx, y0, bz),
            Vec3::new(lx, y1, center.z),
            Vec3::new(rx, y1, center.z),
            n_back,
            colour,
        );
        // Bottom soffit cap (-Y)
        self.push_quad(
            Vec3::new(lx, y0, bz),
            Vec3::new(rx, y0, bz),
            Vec3::new(rx, y0, fz),
            Vec3::new(lx, y0, fz),
            -Vec3::Y,
            colour,
        );
        // Right gable triangle (+X)
        self.push_tri(
            Vec3::new(rx, y0, fz),
            Vec3::new(rx, y0, bz),
            Vec3::new(rx, y1, center.z),
            Vec3::X,
            colour,
        );
        // Left gable triangle (-X)
        self.push_tri(
            Vec3::new(lx, y0, bz),
            Vec3::new(lx, y0, fz),
            Vec3::new(lx, y1, center.z),
            -Vec3::X,
            colour,
        );
        self
    }

    /// Appends a curved/gambrel arched barn roof whose base rests at `y = center.y`,
    /// extruding along Z (`depth`) with arch across X (`width`).
    pub fn add_arched_roof(
        &mut self,
        center: Vec3,
        width: f32,
        depth: f32,
        arch_height: f32,
        segments: u32,
        colour: [u8; 4],
    ) -> &mut Self {
        if !self.finite_vec3(center, "arched roof center")
            || !(width.is_finite() && depth.is_finite() && arch_height.is_finite())
        {
            self.fail("arched roof parameters must be finite");
            return self;
        }
        if width <= 0.0 || depth <= 0.0 || arch_height <= 0.0 || segments < 2 {
            self.fail("arched roof requires positive dimensions and segments >= 2");
            return self;
        }
        let Some(seg_usize) = usize::try_from(segments).ok() else {
            self.fail("arched roof segments overflow");
            return self;
        };
        let Some(profile_len) = seg_usize.checked_add(1) else {
            self.fail("arched roof segments overflow");
            return self;
        };
        let (Some(add_v), Some(add_i)) = (seg_usize.checked_mul(10), seg_usize.checked_mul(12))
        else {
            self.fail("arched roof vertex/index count overflow");
            return self;
        };
        if self.reserve_budget(add_v, add_i, "arched roof").is_none() {
            return self;
        }
        let hx = width * 0.5;
        let hz = depth * 0.5;
        let mut profile = Vec::with_capacity(profile_len);
        for i in 0..=segments {
            let t = i as f32 / segments as f32;
            let theta = std::f32::consts::PI * (1.0 - t); // pi -> 0 (-X to +X)
            let (st, ct) = sin_cos(theta);
            let x = center.x + hx * ct;
            let y = center.y + arch_height * st;
            profile.push((x, y));
        }
        let fz = center.z + hz;
        let bz = center.z - hz;
        for i in 0..segments as usize {
            let (x0, y0) = profile[i];
            let (x1, y1) = profile[i + 1];
            let dx = x1 - x0;
            let dy = y1 - y0;
            let n = Vec3::new(-dy, dx, 0.0).normalize_or_zero();
            self.push_quad(
                Vec3::new(x0, y0, fz),
                Vec3::new(x1, y1, fz),
                Vec3::new(x1, y1, bz),
                Vec3::new(x0, y0, bz),
                n,
                colour,
            );
            // Front (+Z) and back (-Z) fan caps from base center.
            self.push_tri(
                Vec3::new(center.x, center.y, fz),
                Vec3::new(x1, y1, fz),
                Vec3::new(x0, y0, fz),
                Vec3::Z,
                colour,
            );
            self.push_tri(
                Vec3::new(center.x, center.y, bz),
                Vec3::new(x0, y0, bz),
                Vec3::new(x1, y1, bz),
                -Vec3::Z,
                colour,
            );
        }
        self
    }

    /// Appends a tapered cylinder / frustum between `base` and `top`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_tapered_cylinder(
        &mut self,
        base: Vec3,
        top: Vec3,
        r_bottom: f32,
        r_top: f32,
        segments: u32,
        capped: bool,
        colour: [u8; 4],
    ) -> &mut Self {
        if !self.finite_vec3(base, "cylinder base") || !self.finite_vec3(top, "cylinder top") {
            return self;
        }
        if !(r_bottom.is_finite() && r_top.is_finite()) {
            self.fail("cylinder radii must be finite");
            return self;
        }
        if r_bottom <= 0.0 || r_top <= 0.0 || segments < 3 {
            self.fail("cylinder requires positive radii and segments >= 3");
            return self;
        }
        let axis_raw = top - base;
        let len = axis_raw.length();
        if len <= 1e-5 {
            self.fail("cylinder base and top must be distinct");
            return self;
        }
        let axis = axis_raw / len;
        let helper = if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
        let u = helper.cross(axis).normalize_or_zero();
        let v = axis.cross(u).normalize_or_zero();
        let slope = (r_bottom - r_top) / len;

        let seg_usize = match usize::try_from(segments) {
            Ok(s) => s,
            Err(_) => {
                self.fail("cylinder segments overflow");
                return self;
            }
        };
        let ring_verts = seg_usize.checked_add(1).and_then(|n| n.checked_mul(2));
        let cap_verts = if capped {
            seg_usize.checked_add(1).and_then(|n| n.checked_mul(2))
        } else {
            Some(0)
        };
        let add_v = ring_verts.and_then(|rv| cap_verts.and_then(|cv| rv.checked_add(cv)));
        let add_i = seg_usize.checked_mul(if capped { 12 } else { 6 });
        let (Some(add_v), Some(add_i)) = (add_v, add_i) else {
            self.fail("cylinder vertex/index count overflow");
            return self;
        };
        let Some(ring_start) = self.reserve_budget(add_v, add_i, "cylinder") else {
            return self;
        };
        for i in 0..=segments {
            let ang = TAU * (i as f32 / segments as f32);
            let (sa, ca) = sin_cos(ang);
            let radial = u * ca + v * sa;
            let n = (radial + axis * slope).normalize_or_zero();
            self.vertices
                .push(Vertex::new(base + radial * r_bottom, n).colour(colour));
            self.vertices
                .push(Vertex::new(top + radial * r_top, n).colour(colour));
        }
        for i in 0..segments {
            let a = ring_start + i * 2;
            let b = a + 1;
            let c = a + 2;
            let d = a + 3;
            // CCW outward when viewed from outside (radial x axis = tangent).
            self.indices.extend([a, c, d, a, d, b]);
        }
        if capped {
            let b_center = self.vertices.len() as u32;
            self.vertices.push(Vertex::new(base, -axis).colour(colour));
            for i in 0..segments {
                let ang = TAU * (i as f32 / segments as f32);
                let (sa, ca) = sin_cos(ang);
                let radial = u * ca + v * sa;
                self.vertices
                    .push(Vertex::new(base + radial * r_bottom, -axis).colour(colour));
            }
            for i in 0..segments {
                let next = (i + 1) % segments;
                self.indices
                    .extend([b_center, b_center + 1 + next, b_center + 1 + i]);
            }
            let t_center = self.vertices.len() as u32;
            self.vertices.push(Vertex::new(top, axis).colour(colour));
            for i in 0..segments {
                let ang = TAU * (i as f32 / segments as f32);
                let (sa, ca) = sin_cos(ang);
                let radial = u * ca + v * sa;
                self.vertices
                    .push(Vertex::new(top + radial * r_top, axis).colour(colour));
            }
            for i in 0..segments {
                let next = (i + 1) % segments;
                self.indices
                    .extend([t_center, t_center + 1 + i, t_center + 1 + next]);
            }
        }
        self
    }

    /// Appends a parabolic sagging wire/cable between `p0` and `p1` using
    /// rotation-minimizing parallel-transport frames so tubes never twist or pinch.
    #[allow(clippy::too_many_arguments)]
    pub fn add_sagging_wire(
        &mut self,
        p0: Vec3,
        p1: Vec3,
        sag_m: f32,
        radius: f32,
        segments: u32,
        sides: u32,
        colour: [u8; 4],
    ) -> &mut Self {
        if !self.finite_vec3(p0, "wire p0") || !self.finite_vec3(p1, "wire p1") {
            return self;
        }
        if !(sag_m.is_finite() && radius.is_finite()) || radius <= 0.0 || segments < 2 || sides < 3
        {
            self.fail("wire requires finite sag, positive radius, segments >= 2, sides >= 3");
            return self;
        }
        if (p1 - p0).length() <= 1e-4 {
            self.fail("wire endpoints must be distinct");
            return self;
        }
        let Some(stride) = sides.checked_add(1) else {
            self.fail("wire sides overflow u32");
            return self;
        };
        let (Some(seg_plus_1), Some(stride_usize), Some(seg_usize), Some(sides_usize)) = (
            usize::try_from(segments)
                .ok()
                .and_then(|n| n.checked_add(1)),
            usize::try_from(stride).ok(),
            usize::try_from(segments).ok(),
            usize::try_from(sides).ok(),
        ) else {
            self.fail("wire segment/side count overflow");
            return self;
        };
        let (Some(add_v), Some(add_i)) = (
            seg_plus_1.checked_mul(stride_usize),
            seg_usize
                .checked_mul(sides_usize)
                .and_then(|n| n.checked_mul(6)),
        ) else {
            self.fail("wire vertex/index count overflow");
            return self;
        };
        let Some(base) = self.reserve_budget(add_v, add_i, "wire") else {
            return self;
        };
        let mut pts = Vec::with_capacity(seg_plus_1);
        for i in 0..=segments {
            let t = i as f32 / segments as f32;
            let mut p = p0 + (p1 - p0) * t;
            p.y -= 4.0 * sag_m * t * (1.0 - t);
            pts.push(p);
        }
        let tangent_at = |i: usize| -> Vec3 {
            if i == 0 {
                (pts[1] - pts[0]).normalize_or_zero()
            } else if i == pts.len() - 1 {
                (pts[i] - pts[i - 1]).normalize_or_zero()
            } else {
                (pts[i + 1] - pts[i - 1]).normalize_or_zero()
            }
        };
        let mut t_prev = tangent_at(0);
        let helper = if t_prev.y.abs() < 0.9 {
            Vec3::Y
        } else {
            Vec3::X
        };
        let mut u = helper.cross(t_prev).normalize_or_zero();
        let mut v = t_prev.cross(u).normalize_or_zero();

        for (i, &center) in pts.iter().enumerate() {
            let t = tangent_at(i);
            if i > 0 {
                let axis = t_prev.cross(t);
                let sin_a = axis.length();
                if sin_a > 1e-5 {
                    let cos_a = t_prev.dot(t).clamp(-1.0, 1.0);
                    let q = Quat::from_axis_angle(axis / sin_a, atan2(sin_a, cos_a));
                    u = q.rotate(u);
                }
                u = (u - t * u.dot(t)).normalize_or_zero();
                v = t.cross(u).normalize_or_zero();
                t_prev = t;
            }
            for s in 0..=sides {
                let ang = TAU * (s as f32 / sides as f32);
                let (sa, ca) = sin_cos(ang);
                let n = (u * ca + v * sa).normalize_or_zero();
                self.vertices
                    .push(Vertex::new(center + n * radius, n).colour(colour));
            }
        }
        for i in 0..segments {
            let r0 = base + i * stride;
            let r1 = base + (i + 1) * stride;
            for s in 0..sides {
                self.indices
                    .extend([r0 + s, r0 + s + 1, r1 + s + 1, r0 + s, r1 + s + 1, r1 + s]);
            }
        }
        self
    }

    /// Appends a wind-sculpted airy multi-tuft organic foliage crown made of
    /// crisp crossed ruffled leaf sprigs so sky and sunlight filter between twigs.
    #[allow(clippy::too_many_arguments)]
    pub fn add_foliage_cluster(
        &mut self,
        center: Vec3,
        radius: f32,
        lobes: u32,
        lean_xz: [f32; 2],
        seed: u32,
        base_colour: [u8; 4],
        tip_colour: [u8; 4],
    ) -> &mut Self {
        if !self.finite_vec3(center, "foliage center")
            || !radius.is_finite()
            || radius <= 0.0
            || lobes == 0
            || !lean_xz[0].is_finite()
            || !lean_xz[1].is_finite()
        {
            self.fail("foliage cluster requires finite center/lean, positive radius, lobes >= 1");
            return self;
        }
        let mut state = seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        let mut rand01 = || -> f32 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 8) as f32) / ((1u32 << 24) as f32)
        };
        let blend_rgba = |t: f32| -> [u8; 4] {
            let t = t.clamp(0.0, 1.0);
            std::array::from_fn(|i| {
                let a = base_colour[i] as f32;
                let b = tip_colour[i] as f32;
                round(a + (b - a) * t).clamp(0.0, 255.0) as u8
            })
        };
        // Delicate, fine-scale crossed leaf sprigs so foreground trees read as realistic
        // feathery backlit branches & leaves instead of chunky diamonds.
        let tufts_per_lobe = 28u32;
        let add_v = usize::try_from(lobes)
            .ok()
            .and_then(|l| l.checked_mul(tufts_per_lobe as usize))
            .and_then(|t| t.checked_mul(16));
        let add_i = usize::try_from(lobes)
            .ok()
            .and_then(|l| l.checked_mul(tufts_per_lobe as usize))
            .and_then(|t| t.checked_mul(24));
        let (Some(add_v), Some(add_i)) = (add_v, add_i) else {
            self.fail("foliage cluster vertex/index count overflow");
            return self;
        };
        if self
            .reserve_budget(add_v, add_i, "foliage cluster")
            .is_none()
        {
            return self;
        }
        for l in 0..lobes {
            let frac = l as f32 / lobes as f32;
            let phi = frac * TAU * 1.618_034 + rand01() * 0.75;
            let elev = (rand01() * 1.45 - 0.48).clamp(-0.52, 0.94);
            let dist = if l == 0 {
                radius * 0.12
            } else {
                radius * (0.24 + 0.50 * rand01())
            };
            let h_norm = ((elev + 0.52) / 1.46).clamp(0.0, 1.0);
            let (sp, cp) = sin_cos(phi);
            let lobe_c = center
                + Vec3::new(
                    cp * dist + lean_xz[0] * (0.26 + h_norm * 0.88),
                    elev * radius * 0.66,
                    sp * dist + lean_xz[1] * (0.26 + h_norm * 0.88),
                );
            for _ in 0..tufts_per_lobe {
                let ta = rand01() * TAU;
                let te = rand01() * 2.0 - 1.0;
                let tr = radius * (0.05 + 0.25 * rand01());
                let (sta, cta) = sin_cos(ta);
                let horiz = sqrt((1.0 - te * te).max(0.0)) * tr;
                let tc = lobe_c + Vec3::new(cta * horiz, te * tr * 0.68, sta * horiz);
                let sz = radius * (0.042 + 0.048 * rand01());
                let yaw = rand01() * TAU;
                let pitch = (rand01() - 0.5) * 1.3;
                let roll = (rand01() - 0.5) * 1.3;
                let rot = Quat::from_axis_angle(Vec3::Y, yaw)
                    * Quat::from_axis_angle(Vec3::X, pitch)
                    * Quat::from_axis_angle(Vec3::Z, roll);
                let out_dir =
                    (tc - (center - Vec3::new(0.0, radius * 0.3, 0.0))).normalize_or_zero();
                let grad = (((tc.y - (center.y - radius * 0.9)) / (1.85 * radius)) * 0.62
                    + ((-out_dir.x * 0.55 + out_dir.y * 0.45) * 0.5 + 0.25) * 0.38)
                    .clamp(0.0, 1.0);
                let col = blend_rgba(grad);
                for plane in 0..2 {
                    let p_rot = if plane == 0 {
                        rot
                    } else {
                        rot * Quat::from_axis_angle(Vec3::Y, std::f32::consts::FRAC_PI_2)
                    };
                    let p0 = tc + p_rot.rotate(Vec3::new(0.0, -sz * 0.88, 0.0));
                    let p1 = tc + p_rot.rotate(Vec3::new(sz * 0.68, -sz * 0.05, sz * 0.14));
                    let p2 = tc + p_rot.rotate(Vec3::new(0.0, sz * 0.95, -sz * 0.12));
                    let p3 = tc + p_rot.rotate(Vec3::new(-sz * 0.68, sz * 0.05, sz * 0.14));
                    let n_f = (out_dir * 0.65 + p_rot.rotate(Vec3::Z) * 0.35).normalize_or_zero();
                    let n_b = (out_dir * 0.65 - p_rot.rotate(Vec3::Z) * 0.35).normalize_or_zero();
                    self.push_quad(p0, p1, p2, p3, n_f, col);
                    self.push_quad(p0, p3, p2, p1, n_b, col);
                }
            }
        }
        self
    }

    /// Appends a subdivided XZ height grid with finite-difference unit normals
    /// delegated to [`Shape::try_heightfield_bounds`] (`min_span = 1e-5`) and
    /// per-vertex `colour_fn(x, y, z)`.
    pub fn add_height_grid(
        &mut self,
        min_xz: [f32; 2],
        max_xz: [f32; 2],
        seg_x: u32,
        seg_z: u32,
        height_fn: impl FnMut(f32, f32) -> f32,
        mut colour_fn: impl FnMut(f32, f32, f32) -> [u8; 4],
    ) -> &mut Self {
        let grid =
            match Shape::try_heightfield_bounds(min_xz, max_xz, seg_x, seg_z, 1e-5, height_fn) {
                Ok(grid) => grid,
                Err(err) => {
                    self.fail(err);
                    return self;
                }
            };
        let Ok(base) = u32::try_from(self.vertices.len()) else {
            self.fail("height grid vertex count exceeds u32::MAX");
            return self;
        };
        match self.vertices.len().checked_add(grid.vertices.len()) {
            Some(total) if total <= u32::MAX as usize => {}
            _ => {
                self.fail("height grid vertex count exceeds u32::MAX");
                return self;
            }
        }
        let mut rebased = Vec::with_capacity(grid.indices.len());
        for &idx in &grid.indices {
            let Some(mapped) = base.checked_add(idx) else {
                self.fail("height grid index rebasing overflowed u32");
                return self;
            };
            rebased.push(mapped);
        }
        self.vertices.reserve(grid.vertices.len());
        for mut v in grid.vertices {
            v.colour = colour_fn(v.position.x, v.position.y, v.position.z);
            self.vertices.push(v);
        }
        self.indices.extend(rebased);
        self
    }

    /// Validates all accumulated geometry and returns an [`exact_game_3d::Shape`].
    pub fn finish(self) -> Result<Shape, String> {
        if let Some(err) = self.error {
            return Err(err);
        }
        if self.vertices.is_empty()
            || self.indices.is_empty()
            || !self.indices.len().is_multiple_of(3)
        {
            return Err("mesh builder is empty or has incomplete triangles".into());
        }
        let Ok(n_verts) = u32::try_from(self.vertices.len()) else {
            return Err("mesh vertex count exceeds u32::MAX".into());
        };
        for (i, v) in self.vertices.iter().enumerate() {
            if !(v.position.x.is_finite()
                && v.position.y.is_finite()
                && v.position.z.is_finite()
                && v.normal.x.is_finite()
                && v.normal.y.is_finite()
                && v.normal.z.is_finite())
            {
                return Err(format!("vertex {i} has non-finite position or normal"));
            }
            let nlen = v.normal.length();
            if (nlen - 1.0).abs() > 1e-2 {
                return Err(format!("vertex {i} normal is not unit length ({nlen})"));
            }
        }
        for (t, tri) in self.indices.chunks_exact(3).enumerate() {
            if tri[0] >= n_verts || tri[1] >= n_verts || tri[2] >= n_verts {
                return Err(format!("triangle {t} has out-of-bounds index {tri:?}"));
            }
            let a = self.vertices[tri[0] as usize].position;
            let b = self.vertices[tri[1] as usize].position;
            let c = self.vertices[tri[2] as usize].position;
            let area2 = (b - a).cross(c - a).length();
            if !area2.is_finite() || area2 <= 1e-10 {
                return Err(format!("triangle {t} is degenerate (2*area={area2})"));
            }
        }
        Ok(Shape {
            vertices: self.vertices,
            indices: self.indices,
        })
    }
}
