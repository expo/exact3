//! Rigid model records (LLP 1183.007 L6). All integers and floats are little endian.
//!
//! The 40-byte header is `EXAR`, kind 5, version 1, two zero bytes, then counts
//! of vertices, indices, parts, materials, nodes and pictures, then eight zero
//! bytes reserved for a later model version. Sections follow in that order.
//! Vertices are 36 bytes: position, normal, RGBA8 linear colour, then UV.
//! Indices are u32. Parts are 48 bytes: vertex start/count, index start/count,
//! material, a zero word, minimum and maximum position. Materials are 96 bytes:
//! base RGBA, emissive RGB, metallic, roughness, cutoff, flags, a picture-factor presence word,
//! five (picture index, addressing) pairs, normal scale and occlusion strength.
//! A zero presence word and eight zero bytes encode the default factors of one. Flags are
//! alpha mode in bits 0–1 and double-sided in bit 2. Addressing stores glTF's
//! wrap choices as two two-bit fields: clamp 0, repeat 1, mirrored repeat 2.
//! Nodes are 80 bytes: name hash, parent index, source mesh index, local matrix.
//! Pictures are eight-byte handles. An absent index is [`NONE`].
//!
//! Static geometry is flattened into model space. Nodes retain socket names
//! and local transforms without taking per-instance draw records. This rigid
//! version carries no animation or skin. Version 2 is opened by
//! [`crate::animation::AnimatedModel`], keeping this rigid link path unchanged.

use crate::record::{u32_at, u64_at};
use crate::Refused;

pub const HEADER: usize = 40;
pub const VERTEX: usize = 36;
pub const PART: usize = 48;
pub const MATERIAL: usize = 96;
pub const NODE: usize = 80;
pub const NONE: u32 = u32::MAX;
pub const MAX_BYTES: usize = 128 << 20;

/// One flattened material part. Its indices are relative to its first vertex.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub vertices: [u32; 2],
    pub indices: [u32; 2],
    pub material: u32,
    pub bounds: [[f32; 3]; 2],
}

/// A material's factors and its five picture slots: base, normal, metallic-
/// roughness, emissive and occlusion. An absent slot names [`NONE`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    pub base: [f32; 4],
    pub emissive: [f32; 3],
    pub metallic: f32,
    pub roughness: f32,
    pub cutoff: f32,
    pub flags: u32,
    pub normal_scale: f32,
    pub occlusion_strength: f32,
    pub pictures: [[u32; 2]; 5],
}

/// A node's original local transform and parent, retained for named sockets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Node {
    pub name: u64,
    pub parent: u32,
    pub mesh: u32,
    pub matrix: [f32; 16],
}

/// A checked record borrowing its bytes; opening allocates nothing. Counts,
/// ranges, values and references are checked before any section is exposed.
#[derive(Clone, Copy, Debug)]
pub struct ModelRecord<'a> {
    pub(crate) sections: [&'a [u8]; 6],
}

impl<'a> ModelRecord<'a> {
    /// Opens a rigid model, refusing malformed or unsupported records with a
    /// code and the fix to bake again. No model bytes are allocated.
    pub fn read(bytes: &'a [u8]) -> Result<Self, Refused> {
        if bytes.len() < HEADER {
            return Err(Refused::Short);
        }
        if bytes[..4] != *b"EXAR" {
            return Err(Refused::Magic);
        }
        if bytes[4] != 5 {
            return Err(Refused::Kind);
        }
        if bytes[5] != 1 {
            return Err(Refused::Version);
        }
        if bytes[6..8] != [0; 2] || bytes[32..40] != [0; 8] {
            return Err(Refused::Field);
        }
        let counts = [8, 12, 16, 20, 24, 28].map(|at| u32_at(bytes, at));
        if counts[..4].contains(&0) || counts[2] > 256 || counts[3] > 65535 || counts[4] > 65535 {
            return Err(Refused::Bound);
        }
        let strides = [VERTEX, 4, PART, MATERIAL, NODE, 8];
        let size = counts
            .iter()
            .zip(strides)
            .fold(HEADER as u64, |sum, (n, stride)| {
                sum + u64::from(*n) * stride as u64
            });
        if size != bytes.len() as u64 || size > MAX_BYTES as u64 {
            return Err(Refused::Length);
        }
        let mut at = HEADER;
        let sections = std::array::from_fn(|i| {
            let end = at + counts[i] as usize * strides[i];
            let section = &bytes[at..end];
            at = end;
            section
        });
        let record = Self { sections };
        for v in sections[0].chunks_exact(VERTEX) {
            let finite = [0, 4, 8, 12, 16, 20, 28, 32]
                .into_iter()
                .all(|at| float(v, at).is_finite());
            let normal: f32 = [12, 16, 20].map(|at| float(v, at).powi(2)).iter().sum();
            if !finite || !(0.998..=1.0021).contains(&normal) {
                return Err(Refused::Field);
            }
        }
        let mut next = [0; 2];
        for i in 0..counts[2] {
            let p = record.part(i).ok_or(Refused::Index)?;
            if p.material >= counts[3] || p.vertices[1] == 0 || p.indices[1] == 0 {
                return Err(Refused::Index);
            }
            let ends = [p.vertices, p.indices].map(|r| u64::from(r[0]) + u64::from(r[1]));
            if [p.vertices[0], p.indices[0]] != next
                || ends[0] > u64::from(counts[0])
                || ends[1] > u64::from(counts[1])
                || !p.indices[1].is_multiple_of(3)
                || u32_at(sections[2], i as usize * PART + 20) != 0
            {
                return Err(Refused::Length);
            }
            next = ends.map(|v| v as u32);
            let indices = &sections[1][p.indices[0] as usize * 4..next[1] as usize * 4];
            if indices
                .chunks_exact(4)
                .any(|b| u32_at(b, 0) >= p.vertices[1])
            {
                return Err(Refused::Index);
            }
            if !p.bounds.iter().flatten().all(|f| f.is_finite()) {
                return Err(Refused::Field);
            }
            let vertices = &sections[0][p.vertices[0] as usize * VERTEX..next[0] as usize * VERTEX];
            for v in vertices.chunks_exact(VERTEX) {
                if (0..3).any(|j| !(p.bounds[0][j]..=p.bounds[1][j]).contains(&float(v, j * 4))) {
                    return Err(Refused::Rect);
                }
            }
        }
        if next != [counts[0], counts[1]] {
            return Err(Refused::Length);
        }
        for i in 0..counts[3] {
            let m = record.material(i).ok_or(Refused::Index)?;
            let unit = m
                .base
                .into_iter()
                .chain([m.metallic, m.roughness, m.cutoff]);
            let reserved = &sections[3][i as usize * MATERIAL..][..MATERIAL];
            if !unit.into_iter().all(|f| (0.0..=1.0).contains(&f))
                || !m.emissive.iter().all(|f| f.is_finite() && *f >= 0.0)
                || m.flags > 7
                || m.flags & 3 == 3
                || u32_at(reserved, 44) > 1
                || (u32_at(reserved, 44) == 0 && reserved[88..96] != [0; 8])
                || !m.normal_scale.is_finite()
                || !(0.0..=1.0).contains(&m.occlusion_strength)
            {
                return Err(Refused::Field);
            }
            for [picture, address] in m.pictures {
                if picture != NONE && picture >= counts[5] {
                    return Err(Refused::Place);
                }
                if address > 10 || address & 3 == 3 || address >> 2 == 3 {
                    return Err(Refused::Field);
                }
            }
        }
        for i in 0..counts[4] {
            let n = record.node(i).ok_or(Refused::Index)?;
            if n.parent != NONE && n.parent >= i {
                return Err(Refused::Order);
            }
            if !n.matrix.iter().all(|f| f.is_finite())
                || [n.matrix[3], n.matrix[7], n.matrix[11], n.matrix[15]] != [0.0, 0.0, 0.0, 1.0]
            {
                return Err(Refused::Field);
            }
        }
        Ok(record)
    }

    pub fn vertices(&self) -> &'a [u8] {
        self.sections[0]
    }

    pub fn indices(&self) -> &'a [u8] {
        self.sections[1]
    }

    /// Counts of vertices, indices, parts, materials, nodes and pictures.
    pub fn counts(&self) -> [u32; 6] {
        let strides = [VERTEX, 4, PART, MATERIAL, NODE, 8];
        std::array::from_fn(|i| (self.sections[i].len() / strides[i]) as u32)
    }

    pub fn part(&self, i: u32) -> Option<Part> {
        let b = row(self.sections[2], i, PART)?;
        Some(Part {
            vertices: [u32_at(b, 0), u32_at(b, 4)],
            indices: [u32_at(b, 8), u32_at(b, 12)],
            material: u32_at(b, 16),
            bounds: std::array::from_fn(|j| std::array::from_fn(|k| float(b, 24 + j * 12 + k * 4))),
        })
    }

    pub fn material(&self, i: u32) -> Option<Material> {
        let b = row(self.sections[3], i, MATERIAL)?;
        Some(Material {
            base: std::array::from_fn(|j| float(b, j * 4)),
            emissive: std::array::from_fn(|j| float(b, 16 + j * 4)),
            metallic: float(b, 28),
            roughness: float(b, 32),
            cutoff: float(b, 36),
            flags: u32_at(b, 40),
            normal_scale: if b[44] == 0 { 1.0 } else { float(b, 88) },
            occlusion_strength: if b[44] == 0 { 1.0 } else { float(b, 92) },
            pictures: std::array::from_fn(|j| [u32_at(b, 48 + j * 8), u32_at(b, 52 + j * 8)]),
        })
    }

    pub fn node(&self, i: u32) -> Option<Node> {
        let b = row(self.sections[4], i, NODE)?;
        Some(Node {
            name: u64_at(b, 0),
            parent: u32_at(b, 8),
            mesh: u32_at(b, 12),
            matrix: std::array::from_fn(|j| float(b, 16 + j * 4)),
        })
    }

    pub fn picture(&self, i: u32) -> Option<u64> {
        Some(u64_at(row(self.sections[5], i, 8)?, 0))
    }
}

fn float(b: &[u8], at: usize) -> f32 {
    f32::from_bits(u32_at(b, at))
}

fn row(b: &[u8], i: u32, stride: usize) -> Option<&[u8]> {
    b.get((i as usize).checked_mul(stride)?..)?.get(..stride)
}

/// Writes the model layout, then checks the complete record with its reader.
/// Refuses oversized output before allocating it, and malformed input records.
pub fn write(
    vertices: &[u8],
    indices: &[u32],
    parts: &[Part],
    materials: &[Material],
    nodes: &[Node],
    pictures: &[u64],
) -> Result<Vec<u8>, Refused> {
    let counts = [
        vertices.len() / VERTEX,
        indices.len(),
        parts.len(),
        materials.len(),
        nodes.len(),
        pictures.len(),
    ];
    let strides = [VERTEX, 4, PART, MATERIAL, NODE, 8];
    let size = counts
        .iter()
        .zip(strides)
        .try_fold(HEADER, |sum, (n, stride)| {
            sum.checked_add(n.checked_mul(stride)?)
        });
    let size = size.filter(|n| *n <= MAX_BYTES).ok_or(Refused::Bound)?;
    if !vertices.len().is_multiple_of(VERTEX) {
        return Err(Refused::Length);
    }
    let mut out = Vec::new();
    out.try_reserve_exact(size).map_err(|_| Refused::Bound)?;
    out.extend(b"EXAR\x05\x01\0\0");
    counts
        .iter()
        .for_each(|n| out.extend((*n as u32).to_le_bytes()));
    out.extend([0; 8]);
    out.extend(vertices);
    indices.iter().for_each(|i| out.extend(i.to_le_bytes()));
    for p in parts {
        for n in [
            p.vertices[0],
            p.vertices[1],
            p.indices[0],
            p.indices[1],
            p.material,
            0,
        ] {
            out.extend(n.to_le_bytes());
        }
        p.bounds
            .iter()
            .flatten()
            .for_each(|f| out.extend(f.to_le_bytes()));
    }
    for m in materials {
        for f in m
            .base
            .into_iter()
            .chain(m.emissive)
            .chain([m.metallic, m.roughness, m.cutoff])
        {
            out.extend(f.to_le_bytes());
        }
        out.extend(m.flags.to_le_bytes());
        let factors = m.normal_scale != 1.0 || m.occlusion_strength != 1.0;
        out.extend(u32::from(factors).to_le_bytes());
        m.pictures
            .iter()
            .flatten()
            .for_each(|n| out.extend(n.to_le_bytes()));
        if factors {
            out.extend(m.normal_scale.to_le_bytes());
            out.extend(m.occlusion_strength.to_le_bytes());
        } else {
            out.extend([0; 8]);
        }
    }
    for n in nodes {
        out.extend(n.name.to_le_bytes());
        out.extend(n.parent.to_le_bytes());
        out.extend(n.mesh.to_le_bytes());
        n.matrix.iter().for_each(|f| out.extend(f.to_le_bytes()));
    }
    pictures.iter().for_each(|p| out.extend(p.to_le_bytes()));
    ModelRecord::read(&out)?;
    Ok(out)
}
