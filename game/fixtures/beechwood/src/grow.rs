//! The wood, grown when the renderer starts: where each tree stands and how much
//! of it to build, the saplings, ferns and fallen logs along the lane, and the
//! ground they stand on. Nothing here is saved or hashed: the same seed grows
//! the same wood, and the simulation never reads it.

use crate::path;
use crate::tree::{self, Detail, Spec};
use core::ops::{Add, Mul, Neg, Sub};

/// A point or direction of the generator.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl V3 {
    pub const X: V3 = V3::new(1.0, 0.0, 0.0);
    pub const Y: V3 = V3::new(0.0, 1.0, 0.0);

    pub const fn new(x: f32, y: f32, z: f32) -> V3 {
        V3 { x, y, z }
    }

    pub fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn cross(self, o: V3) -> V3 {
        V3::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// The unit vector along this one; zero stays zero.
    pub fn normalize(self) -> V3 {
        let l = self.length();
        if l > 1e-12 {
            self * (1.0 / l)
        } else {
            V3::default()
        }
    }
}

impl Add for V3 {
    type Output = V3;
    fn add(self, o: V3) -> V3 {
        V3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl Sub for V3 {
    type Output = V3;
    fn sub(self, o: V3) -> V3 {
        V3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl Mul<f32> for V3 {
    type Output = V3;
    fn mul(self, k: f32) -> V3 {
        V3::new(self.x * k, self.y * k, self.z * k)
    }
}

impl Neg for V3 {
    type Output = V3;
    fn neg(self) -> V3 {
        V3::new(-self.x, -self.y, -self.z)
    }
}

/// A small generator of numbers: the same seed, the same wood.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0xd1b5_4a32_d192_ed03)
    }

    pub fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let x = ((self.0 >> 18) ^ self.0) >> 27;
        let r = (self.0 >> 59) as u32;
        (x as u32).rotate_right(r)
    }

    /// In `[0, 1)`.
    pub fn f(&mut self) -> f32 {
        (self.next() >> 8) as f32 / (1u32 << 24) as f32
    }

    /// In `[-1, 1)`.
    pub fn signed(&mut self) -> f32 {
        self.f() * 2.0 - 1.0
    }

    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.f()
    }
}

/// A unit vector folded onto the octahedron, sixteen bits a coordinate.
pub fn oct(v: V3) -> u32 {
    let v = v.normalize();
    let l1 = v.x.abs() + v.y.abs() + v.z.abs();
    if l1 < 1e-12 {
        return oct(V3::Y);
    }
    let (mut x, mut y) = (v.x / l1, v.y / l1);
    if v.z < 0.0 {
        let (ox, oy) = (x, y);
        x = (1.0 - oy.abs()) * if ox >= 0.0 { 1.0 } else { -1.0 };
        y = (1.0 - ox.abs()) * if oy >= 0.0 { 1.0 } else { -1.0 };
    }
    let q = |c: f32| ((c * 0.5 + 0.5).max(0.0).min(1.0) * 65535.0 + 0.5) as u32;
    q(x) | q(y) << 16
}

/// Vertices of 28 bytes (position, packed normal, two coordinates, a packed
/// word) and the triangles through them.
#[derive(Default)]
pub struct Mesh {
    pub vertices: Vec<u8>,
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn vertex(&mut self, p: V3, normal: u32, uv: [f32; 2], info: u32) {
        for f in [p.x, p.y, p.z] {
            self.vertices.extend_from_slice(&f.to_le_bytes());
        }
        self.vertices.extend_from_slice(&normal.to_le_bytes());
        for f in uv {
            self.vertices.extend_from_slice(&f.to_le_bytes());
        }
        self.vertices.extend_from_slice(&info.to_le_bytes());
    }

    pub fn len(&self) -> usize {
        self.vertices.len() / 28
    }

    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty()
    }
}

/// One instance a counted draw reads from the producer's records: a point, a
/// size, and four words.
#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub at: [f32; 3],
    pub size: f32,
    pub words: [u32; 4],
}

impl Item {
    pub fn bytes(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, f) in [self.at[0], self.at[1], self.at[2], self.size].iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
        }
        for (i, w) in self.words.iter().enumerate() {
            out[16 + i * 4..20 + i * 4].copy_from_slice(&w.to_le_bytes());
        }
        out
    }
}

/// Everything the producer draws that does not move with the clock.
pub struct Forest {
    pub bark: Mesh,
    pub ground: Mesh,
    pub sprays: Vec<Item>,
    pub fronds: Vec<Item>,
    pub trunks: Vec<(V3, f32)>,
}

/// Where the eye walks: the nearest it comes to a point of the ground.
fn from_walk(x: f32, z: f32) -> f32 {
    let zc = z.max(-7.5).min(8.5);
    let dx = x - path::lane_x(zc);
    let dz = z - zc;
    (dx * dx + dz * dz).sqrt()
}

/// Trees placed by hand: two old beeches that frame the lane where the walk
/// ends, and a veteran on the right that the sun stands behind.
fn placed() -> Vec<(f32, f32, f32, f32)> {
    let lane = path::lane_x;
    vec![
        (lane(-13.5) - 2.9, -13.5, 31.0, 0.58),
        (lane(-15.0) + 3.1, -15.0, 29.0, 0.52),
        (lane(-3.0) + 4.6, -3.0, 33.0, 0.7),
        (lane(-27.0) - 4.0, -27.0, 30.0, 0.5),
        (lane(-34.0) + 3.6, -34.0, 28.0, 0.46),
        (lane(4.0) - 4.4, 4.0, 30.0, 0.55),
    ]
}

/// Grows the whole wood.
pub fn grow() -> Forest {
    let mut bark = Mesh::default();
    let mut sprays: Vec<Item> = Vec::new();
    let mut fronds: Vec<Item> = Vec::new();
    let mut trunks: Vec<(V3, f32)> = Vec::new();
    let mut rng = Rng::new(0xbeec);

    let mut stands: Vec<(f32, f32, f32, f32)> = placed();
    let sun_flat = path::SUN[0].hypot(path::SUN[2]);
    let cell = 8.2f32;
    let (x0, x1, z0, z1) = (-72.0f32, 72.0f32, -205.0f32, 12.0f32);
    let mut z = z0;
    while z < z1 {
        let mut x = x0;
        while x < x1 {
            let px = x + cell * (0.5 + 0.8 * rng.signed() * 0.5);
            let pz = z + cell * (0.5 + 0.8 * rng.signed() * 0.5);
            let keep = rng.f() > 0.1;
            let height = rng.range(24.0, 34.0);
            let radius = rng.range(0.3, 0.52);
            x += cell;
            if !keep {
                continue;
            }
            let off = (px - path::lane_x(pz)).abs();
            if off < 2.8 {
                continue;
            }
            // Only what the walk can see, or what shades what it sees: the sun
            // is ahead and to the right, so shade falls back and to the left.
            let ahead = (10.0 - pz).max(0.0);
            let side = px - path::lane_x(pz);
            if side < -(ahead * 0.95 + 10.0) || side > ahead * 1.5 + 14.0 {
                continue;
            }
            // A clearing toward the sun, so its light comes in under the crowns.
            let (cx, cz) = (path::SUN[0] / sun_flat * 92.0, path::SUN[2] / sun_flat * 92.0);
            if (px - cx).hypot(pz - cz) < 34.0 {
                continue;
            }
            if stands.iter().any(|s| (s.0 - px).hypot(s.1 - pz) < 4.2) {
                continue;
            }
            stands.push((px, pz, height, radius));
        }
        z += cell;
    }
    let mut counts = [0usize; 3];
    for (i, &(x, z, height, radius)) in stands.iter().enumerate() {
        let d = from_walk(x, z);
        let detail = if d < 24.0 {
            Detail::Near
        } else if d < 60.0 {
            Detail::Middle
        } else {
            Detail::Far
        };
        counts[detail as usize] += 1;
        let base = V3::new(x, path::ground(x, z) - 0.05, z);
        trunks.push((base, radius));
        let autumn = rng.range(0.12, 0.78);
        tree::grow(
            Spec {
                base,
                height,
                radius,
                seed: 0x5eed_0000 + i as u64,
                detail,
                autumn,
            },
            &mut bark,
            &mut sprays,
        );
    }

    // Two saplings where the walk begins, so it starts among lit leaves.
    for (i, (off, z, height)) in [(1.35f32, 6.1f32, 1.75f32), (-1.6, 4.6, 1.3), (1.9, 3.0, 2.2)]
        .into_iter()
        .enumerate()
    {
        let x = path::lane_x(z) + off;
        let base = V3::new(x, path::ground(x, z), z);
        tree::sapling(base, height, 0x4e50 + i as u64, &mut bark, &mut sprays);
    }

    // Saplings along the lane, thick near it and thinning away.
    let mut placed_saplings = 0;
    let mut tries = 0;
    while placed_saplings < 190 && tries < 5000 {
        tries += 1;
        let z = rng.range(-55.0, 7.0);
        let side = if rng.f() < 0.5 { -1.0 } else { 1.0 };
        let off = 1.7 + rng.f() * rng.f() * 16.0;
        let x = path::lane_x(z) + side * off;
        if trunks.iter().any(|(b, r)| (b.x - x).hypot(b.z - z) < r + 0.9) {
            continue;
        }
        if off < 2.6 && rng.f() < 0.5 {
            continue;
        }
        let height = rng.range(0.7, 3.4) * if off < 3.0 { 0.7 } else { 1.0 };
        let base = V3::new(x, path::ground(x, z), z);
        tree::sapling(base, height, 0xa11 + placed_saplings as u64, &mut bark, &mut sprays);
        placed_saplings += 1;
    }

    // Ferns, gone bronze, in drifts beside the lane.
    let mut ferns = 0;
    let mut tries = 0;
    while ferns < 420 && tries < 8000 {
        tries += 1;
        let z = rng.range(-60.0, 7.5);
        let side = if rng.f() < 0.5 { -1.0 } else { 1.0 };
        let off = 1.45 + rng.f() * rng.f() * 20.0;
        let x = path::lane_x(z) + side * off;
        // Drifts: keep a fern where a slow pattern says so.
        let drift = (x * 0.23).sin() * (z * 0.17 + 1.0).sin() + 0.35 * (x * 0.07 - z * 0.11).sin();
        if drift < -0.15 && rng.f() < 0.8 {
            continue;
        }
        if trunks.iter().any(|(b, r)| (b.x - x).hypot(b.z - z) < r + 0.5) {
            continue;
        }
        let y = path::ground(x, z);
        let n = 7 + (rng.f() * 8.0) as u32;
        let size = rng.range(0.55, 1.15) * if off < 2.2 { 0.75 } else { 1.0 };
        let colour = (0.45 + 0.4 * rng.f() + 0.15 * (1.0 - off / 20.0)).min(1.0);
        let mut az = rng.f() * 6.3;
        for _ in 0..n {
            az += 2.399_963 + rng.signed() * 0.25;
            let elevation = rng.range(0.55, 1.15);
            let dir = V3::new(az.cos() * elevation.cos(), elevation.sin(), az.sin() * elevation.cos());
            let side_v = V3::Y.cross(dir).normalize();
            let byte = |v: f32| (v.max(0.0).min(1.0) * 255.0) as u32;
            let packed = byte(rng.range(0.4, 1.0))
                | byte(colour + rng.signed() * 0.12) << 8
                | byte(rng.range(0.6, 1.0)) << 16
                | byte(rng.range(0.3, 0.9)) << 24;
            fronds.push(Item {
                at: [x + dir.x * 0.04, y - 0.02, z + dir.z * 0.04],
                size: size * rng.range(0.75, 1.1),
                words: [oct(dir), oct(side_v), rng.next(), packed],
            });
        }
        ferns += 1;
    }

    // Fallen logs: one by the lane, two further in.
    let logs = [
        (path::lane_x(-11.0) + 5.2, -11.0, -1.25f32, 7.0f32, 0.36f32),
        (path::lane_x(-19.0) - 4.5, -19.0, -0.9, 9.0, 0.42),
        (path::lane_x(-31.0) + 6.5, -31.0, 1.9, 8.0, 0.3),
    ];
    for (i, (x, z, angle, length, radius)) in logs.into_iter().enumerate() {
        let dir = V3::new(angle.cos(), 0.0, angle.sin());
        let start = V3::new(x, 0.0, z) - dir * (length * 0.5);
        tree::log(start, dir, length, radius, 0x106 + i as u64, &mut bark);
    }

    let ground = ground(&trunks);
    eprintln!(
        "beechwood: {} trees ({} near, {} middle, {} far), {} sprays, {} fronds, {} bark vertices, {} bark triangles, {} ground vertices",
        stands.len(),
        counts[0],
        counts[1],
        counts[2],
        sprays.len(),
        fronds.len(),
        bark.len(),
        bark.indices.len() / 3,
        ground.len()
    );
    Forest {
        bark,
        ground,
        sprays,
        fronds,
        trunks,
    }
}

/// The ground: a grid dense where the eye walks and coarse far off, each vertex
/// saying how close it is to a trunk (moss, and shade from the sky).
fn ground(trunks: &[(V3, f32)]) -> Mesh {
    let mut mesh = Mesh::default();
    let (nx, nz) = (420u32, 520u32);
    // Trunks by cell, so each vertex looks at the few around it.
    let cell = 8.0f32;
    let key = |x: f32, z: f32| ((x / cell).floor() as i32, (z / cell).floor() as i32);
    let mut cells: std::collections::BTreeMap<(i32, i32), Vec<(V3, f32)>> = Default::default();
    for &(b, r) in trunks {
        cells.entry(key(b.x, b.z)).or_default().push((b, r));
    }
    let map_x = |s: f32| -> f32 { 85.0 * s.signum() * s.abs().powf(1.75) };
    let map_z = |s: f32| -> f32 {
        if s >= 0.0 {
            -4.0 + 30.0 * s.powf(1.6)
        } else {
            -4.0 - 215.0 * (-s).powf(1.75)
        }
    };
    for j in 0..=nz {
        let sz = j as f32 / nz as f32 * 2.0 - 1.0;
        let z = map_z(sz);
        let centre = path::lane_x(z);
        for i in 0..=nx {
            let sx = i as f32 / nx as f32 * 2.0 - 1.0;
            let x = centre + map_x(sx);
            let y = path::ground(x, z);
            let e = 0.05;
            let dx = path::ground(x + e, z) - path::ground(x - e, z);
            let dz = path::ground(x, z + e) - path::ground(x, z - e);
            let normal = V3::new(-dx, 2.0 * e, -dz).normalize();
            let (cx, cz) = key(x, z);
            let mut near = f32::MAX;
            for gx in cx - 1..=cx + 1 {
                for gz in cz - 1..=cz + 1 {
                    if let Some(list) = cells.get(&(gx, gz)) {
                        for (b, r) in list {
                            let d = ((b.x - x).hypot(b.z - z) - r).max(0.0);
                            near = near.min(d);
                        }
                    }
                }
            }
            let moss = (1.0 - near / 1.8).max(0.0);
            let open = 1.0 - 0.55 * (1.0 - near / 3.5).max(0.0);
            let seed = ((x * 7.1).sin() * 1000.0).fract().abs();
            mesh.vertex(
                V3::new(x, y, z),
                oct(normal),
                [x, z],
                tree::info(moss, open, 4, (seed * 255.0) as u8),
            );
        }
    }
    let row = nx + 1;
    for j in 0..nz {
        for i in 0..nx {
            let a = j * row + i;
            let b = a + 1;
            let c = a + row;
            let d = c + 1;
            // Upward: z grows with j, so a, c, b turns counter-clockwise from above.
            mesh.indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    mesh
}
