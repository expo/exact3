//! A beech, grown: a trunk that flares into its roots, limbs that climb into a
//! dome, branches that spread level, twigs that carry flat sprays of leaves, and
//! surface roots that run into the ground. Every part is a tube of rings whose
//! normals come from the rings themselves.

use crate::grow::{oct, Item, Mesh, Rng, V3};
use crate::path;

/// How finely a tree is built: near the lane, in the middle distance, or far off
/// in the mist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    Near,
    Middle,
    Far,
}

/// A tree to grow.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub base: V3,
    pub height: f32,
    pub radius: f32,
    pub seed: u64,
    pub detail: Detail,
    /// How far into autumn its leaves are, nought to one.
    pub autumn: f32,
}

/// What a vertex's last word says of the surface: how far it bends in the wind,
/// how open it is to the sky, what it is, and a number of its own.
pub fn info(flex: f32, open: f32, kind: u8, seed: u8) -> u32 {
    let byte = |v: f32| (v.max(0.0).min(1.0) * 255.0 + 0.5) as u32;
    byte(flex) | byte(open) << 8 | u32::from(kind) << 16 | u32::from(seed) << 24
}

/// Surface kinds the bark shader tells apart.
pub const TRUNK: u8 = 0;
pub const BRANCH: u8 = 1;
pub const ROOT: u8 = 2;
pub const LOG: u8 = 3;
pub const STEM: u8 = 5;

/// One ring of a tube: its centre, its radius, how far it bends, and how open it
/// is to the sky.
#[derive(Clone, Copy, Debug)]
pub struct Ring {
    pub at: V3,
    pub radius: f32,
    pub flex: f32,
    pub open: f32,
}

/// A tube through `rings`, `sides` around. `flare` widens the rings near the
/// ground into lobes at the root angles it names (radians, with the trunk's
/// frame); `kind` and `seed` go into each vertex.
pub fn tube(mesh: &mut Mesh, rings: &[Ring], sides: u32, kind: u8, seed: u8, flare: &[f32]) {
    if rings.len() < 2 {
        return;
    }
    let n = rings.len();
    // Frames by parallel transport, so the seam does not twist.
    let mut frames: Vec<(V3, V3)> = Vec::with_capacity(n);
    let t0 = (rings[1].at - rings[0].at).normalize();
    let seed_axis = if t0.y.abs() < 0.9 { V3::Y } else { V3::X };
    let mut normal = seed_axis.cross(t0).normalize();
    for i in 0..n {
        let a = rings[i.saturating_sub(1)].at;
        let b = rings[(i + 1).min(n - 1)].at;
        let t = (b - a).normalize();
        normal = (normal - t * normal.dot(t)).normalize();
        frames.push((normal, t.cross(normal)));
    }
    let base_y = rings[0].at.y;
    let columns = sides + 1;
    let mut points: Vec<V3> = Vec::with_capacity(n * columns as usize);
    let mut length = 0.0f32;
    let mut along: Vec<f32> = Vec::with_capacity(n);
    for (i, ring) in rings.iter().enumerate() {
        if i > 0 {
            length += (ring.at - rings[i - 1].at).length();
        }
        along.push(length);
        let (nn, bb) = frames[i];
        let height = ring.at.y - base_y;
        for k in 0..columns {
            let theta = k as f32 / sides as f32 * core::f32::consts::TAU;
            let (s, c) = theta.sin_cos();
            let mut r = ring.radius;
            if !flare.is_empty() {
                let mut lobes = 0.0f32;
                for root in flare {
                    let mut d = (theta - root).abs() % core::f32::consts::TAU;
                    if d > core::f32::consts::PI {
                        d = core::f32::consts::TAU - d;
                    }
                    lobes = lobes.max((-(d / 0.42) * (d / 0.42)).exp());
                }
                let rise = (-(height.max(0.0)) / 0.55).exp();
                r *= 1.0 + rise * (0.28 + 0.75 * lobes);
            }
            points.push(ring.at + (nn * c + bb * s) * r);
        }
    }
    let first = (mesh.vertices.len() / 28) as u32;
    let at = |i: usize, k: usize| points[i * columns as usize + k];
    for i in 0..n {
        for k in 0..columns as usize {
            let (kp, km) = (
                if k + 1 < columns as usize { k + 1 } else { 1 },
                if k > 0 { k - 1 } else { sides as usize - 1 },
            );
            let around = at(i, kp) - at(i, km);
            let up = at((i + 1).min(n - 1), k) - at(i.saturating_sub(1), k);
            let mut normal = around.cross(up).normalize();
            if normal.length() < 0.5 {
                normal = (at(i, k) - rings[i].at).normalize();
            }
            let ring = rings[i];
            mesh.vertex(
                at(i, k),
                oct(normal),
                [k as f32 / sides as f32, along[i]],
                info(ring.flex, ring.open, kind, seed),
            );
        }
    }
    for i in 0..n as u32 - 1 {
        for k in 0..sides {
            let a = first + i * columns + k;
            let b = a + 1;
            let c = a + columns;
            let d = c + 1;
            mesh.indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }
}

/// What a tree keeps while it grows: its spec, the centre and half-size of its
/// crown, and where the generator puts what it makes.
struct Grower<'a> {
    spec: Spec,
    rng: Rng,
    crown: V3,
    reach: V3,
    mesh: &'a mut Mesh,
    sprays: &'a mut Vec<Item>,
    seed: u8,
}

impl Grower<'_> {
    /// How open a point of the crown is to the sky: little deep inside it, all
    /// of it at its rim and top.
    fn open(&self, p: V3) -> f32 {
        let d = p - self.crown;
        let q = V3::new(d.x / self.reach.x, d.y / self.reach.y, d.z / self.reach.z);
        let r = q.length();
        let top = (d.y / self.reach.y).max(0.0);
        (0.22 + 0.62 * r * r + 0.25 * top).min(1.0)
    }

    fn sides(&self, radius: f32) -> u32 {
        let full = match self.spec.detail {
            Detail::Near => 1.0,
            Detail::Middle => 0.6,
            Detail::Far => 0.4,
        };
        let s = (radius * 70.0 * full).max(3.0).min(24.0 * full);
        (s as u32).max(3)
    }

    /// One limb, branch or twig: its tube, its children, and its sprays.
    #[allow(clippy::too_many_arguments)]
    fn branch(&mut self, depth: u32, start: V3, dir: V3, len: f32, r0: f32, flex0: f32) {
        let seglen = [1.4, 0.9, 0.55, 0.32][depth.min(3) as usize];
        let segs = ((len / seglen) as usize).max(2).min(14);
        let mut rings: Vec<Ring> = Vec::with_capacity(segs + 1);
        let mut p = start;
        let mut d = dir;
        let wander = self.rng.range(0.6, 1.4);
        for i in 0..=segs {
            let t = i as f32 / segs as f32;
            let r = r0 * (1.0 - 0.62 * t);
            let flex = flex0 + (1.0 - flex0) * t * [0.25, 0.4, 0.55, 0.7][depth.min(3) as usize];
            rings.push(Ring {
                at: p,
                radius: r,
                flex,
                open: self.open(p),
            });
            // Limbs climb; branches and twigs spread level and droop at the tip.
            let tropism = match depth {
                1 => 0.05,
                2 => -0.02 - 0.05 * t,
                _ => -0.06 * t,
            };
            let jitter = V3::new(self.rng.signed(), self.rng.signed() * 0.6, self.rng.signed());
            d = (d + V3::Y * tropism + jitter * (0.14 * wander)).normalize();
            p = p + d * (len / segs as f32);
        }
        let draw = match self.spec.detail {
            Detail::Near => depth <= 3,
            Detail::Middle => depth <= 2,
            Detail::Far => depth <= 1,
        };
        if draw && r0 > 0.004 {
            let sides = self.sides(r0);
            tube(self.mesh, &rings, sides, BRANCH, self.seed, &[]);
        }
        let point = |t: f32| -> (V3, f32) {
            let f = t * segs as f32;
            let i = (f as usize).min(segs - 1);
            let a = rings[i];
            let b = rings[i + 1];
            let u = f - i as f32;
            (a.at + (b.at - a.at) * u, a.radius + (b.radius - a.radius) * u)
        };
        if depth < 3 {
            let count = [0, 7, 6, 7][depth as usize] + (self.rng.f() * 2.0) as u32;
            let mut az = self.rng.f() * core::f32::consts::TAU;
            for c in 0..count {
                let t = 0.28 + 0.68 * (c as f32 + self.rng.f() * 0.7) / count as f32;
                let (at, r) = point(t);
                az += 2.399_963;
                let local = rings[((t * segs as f32) as usize).min(segs)].at;
                let ahead = (point((t + 0.05).min(1.0)).0 - local).normalize();
                let side = perpendicular(ahead, az);
                let angle = self.rng.range(0.7, 1.15);
                let mut child = ahead * angle.cos() + side * angle.sin();
                // Away from the trunk, and level for the smaller wood.
                let away = V3::new(at.x - self.spec.base.x, 0.0, at.z - self.spec.base.z).normalize();
                child = child + away * 0.35;
                if depth >= 1 {
                    child.y *= 0.55;
                }
                let child = child.normalize();
                let shrink = self.rng.range(0.5, 0.72) * (1.0 - 0.42 * t);
                let flex = flex0 + (1.0 - flex0) * t * 0.35;
                self.branch(depth + 1, at, child, len * shrink, r * 0.62, flex);
            }
        }
        if depth >= 2 {
            self.sprays_along(&rings, depth, flex0);
        }
    }

    /// Sprays along the outer part of a branch, on alternate sides, and one at
    /// its tip.
    fn sprays_along(&mut self, rings: &[Ring], depth: u32, flex0: f32) {
        let scale = match self.spec.detail {
            Detail::Near => 1.0,
            Detail::Middle => 1.45,
            Detail::Far => 2.2,
        };
        let spacing = if depth == 2 { 0.24 } else { 0.16 } * scale;
        let mut length = 0.0;
        for w in rings.windows(2) {
            length += (w[1].at - w[0].at).length();
        }
        let start = if depth == 2 { 0.3 } else { 0.12 } * length;
        let mut s = start + self.rng.f() * spacing;
        let mut side = if self.rng.f() < 0.5 { 1.0 } else { -1.0 };
        while s < length + spacing * 0.5 {
            let (at, ahead, flex) = walk(rings, s.min(length));
            let flat = V3::new(ahead.x, ahead.y * 0.3, ahead.z).normalize();
            let across = flat.cross(V3::Y).normalize() * side;
            let tip = s >= length;
            let turn = if tip { 0.0 } else { self.rng.range(0.55, 1.15) };
            let mut axis = flat * turn.cos() + across * turn.sin();
            axis.y += self.rng.range(-0.25, 0.12) - 0.1 * (s / length);
            let axis = axis.normalize();
            let tilt = V3::new(self.rng.signed(), 0.0, self.rng.signed()) * 0.45;
            let up = (V3::Y + tilt + across * 0.25).normalize();
            let size = self.rng.range(0.44, 0.64) * scale;
            self.spray(at, axis, up, size, flex.max(flex0));
            side = -side;
            s += spacing * self.rng.range(0.8, 1.25);
        }
    }

    fn spray(&mut self, at: V3, axis: V3, up: V3, size: f32, flex: f32) {
        let open = self.open(at + axis * size * 0.5);
        let height = (at.y - self.spec.base.y) / self.spec.height.max(1.0);
        let turn = (self.spec.autumn + 0.25 * height + 0.35 * (open - 0.5) + self.rng.signed() * 0.18)
            .max(0.0)
            .min(1.0);
        let packed = info(flex, open, 0, 0) & 0xffff | ((turn * 255.0) as u32) << 16;
        self.sprays.push(Item {
            at: [at.x, at.y, at.z],
            size,
            words: [oct(axis), oct(up), self.rng.next(), packed],
        });
    }
}

/// A unit vector across `dir`, turned by `angle` about it.
fn perpendicular(dir: V3, angle: f32) -> V3 {
    let seed = if dir.y.abs() < 0.9 { V3::Y } else { V3::X };
    let a = dir.cross(seed).normalize();
    let b = dir.cross(a);
    a * angle.cos() + b * angle.sin()
}

/// The point `s` metres along a tube's rings, its direction there, and its flex.
fn walk(rings: &[Ring], s: f32) -> (V3, V3, f32) {
    let mut left = s;
    for w in rings.windows(2) {
        let l = (w[1].at - w[0].at).length();
        if left <= l || core::ptr::eq(w, rings.windows(2).last().unwrap_or(w)) {
            let u = (left / l.max(1e-6)).min(1.0);
            let d = (w[1].at - w[0].at).normalize();
            return (w[0].at + (w[1].at - w[0].at) * u, d, w[0].flex + (w[1].flex - w[0].flex) * u);
        }
        left -= l;
    }
    let last = rings[rings.len() - 1];
    (last.at, V3::Y, last.flex)
}

/// Grows one beech into the mesh and the sprays.
pub fn grow(spec: Spec, mesh: &mut Mesh, sprays: &mut Vec<Item>) {
    let mut rng = Rng::new(spec.seed);
    let h = spec.height;
    let crown_radius = h * rng.range(0.2, 0.27);
    let crown = spec.base + V3::Y * (h * 0.66);
    let reach = V3::new(crown_radius, h * 0.36, crown_radius);
    let seed = (rng.next() & 0xff) as u8;
    // The trunk: a slight lean and a slow bend, from below the ground to the top.
    let lean = V3::new(rng.signed() * 0.025, 1.0, rng.signed() * 0.025);
    let bend = V3::new(rng.signed(), 0.0, rng.signed()) * (0.35 * h / 30.0);
    let phase = rng.f() * 6.0;
    let rings_n = match spec.detail {
        Detail::Near => 34,
        Detail::Middle => 18,
        Detail::Far => 10,
    };
    let top = h * 0.93;
    let fork = rng.range(0.4, 0.52);
    let trunk_at = |s: f32| -> V3 {
        let y = s * top;
        spec.base
            + V3::new(lean.x * y, y, lean.z * y)
            + bend * ((s * 2.6 + phase).sin() * s)
    };
    let trunk_r = |s: f32| -> f32 {
        let below = if s < fork { 1.0 - 0.32 * s / fork } else { 0.68 * (1.0 - (s - fork) / (1.0 - fork)).powf(1.15) };
        (spec.radius * below).max(0.025)
    };
    let mut rings = Vec::with_capacity(rings_n + 2);
    // Two rings low and close together so the flare has room to curve.
    let starts = [-0.02f32, 0.0, 0.012, 0.03, 0.055];
    for s in starts {
        rings.push(Ring {
            at: trunk_at(s) - V3::Y * if s < 0.0 { 0.4 } else { 0.0 },
            radius: trunk_r(s.max(0.0)),
            flex: 0.0,
            open: 0.5,
        });
    }
    for i in 1..=rings_n {
        let s = 0.055 + 0.945 * i as f32 / rings_n as f32;
        let at = trunk_at(s);
        let flex = 0.12 * s * s;
        let open = if s < 0.4 { 0.5 + 0.2 * s } else { 0.6 };
        rings.push(Ring {
            at,
            radius: trunk_r(s),
            flex,
            open,
        });
    }
    let roots: Vec<f32> = (0..rng.range(5.0, 7.5) as usize)
        .map(|_| rng.f() * core::f32::consts::TAU)
        .collect();
    let sides = match spec.detail {
        Detail::Near => 28,
        Detail::Middle => 16,
        Detail::Far => 9,
    };
    tube(mesh, &rings, sides, TRUNK, seed, &roots);
    let mut g = Grower {
        spec,
        rng: Rng::new(spec.seed ^ 0x9e37_79b9_7f4a_7c15),
        crown,
        reach,
        mesh,
        sprays,
        seed,
    };
    // Surface roots, running out from the lobes of the flare.
    if spec.detail != Detail::Far {
        let frame_t = (rings[2].at - rings[0].at).normalize();
        let frame_n = (if frame_t.y.abs() < 0.9 { V3::Y } else { V3::X }).cross(frame_t).normalize();
        let frame_b = frame_t.cross(frame_n);
        for &angle in &roots {
            let (s, c) = angle.sin_cos();
            let out = (frame_n * c + frame_b * s).normalize();
            let length = g.rng.range(1.3, 3.2) * spec.radius / 0.45;
            let r0 = spec.radius * g.rng.range(0.26, 0.36);
            let mut rr = Vec::new();
            let steps = 9;
            let mut dir = V3::new(out.x, 0.0, out.z).normalize();
            let mut p = spec.base + dir * (spec.radius * 0.7);
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let r = r0 * (1.0 - 0.85 * t);
                let ground = path::ground(p.x, p.z);
                let y = ground + r * (0.55 - 0.9 * t) + 0.18 * (1.0 - t) * (1.0 - t);
                rr.push(Ring {
                    at: V3::new(p.x, y, p.z),
                    radius: r,
                    flex: 0.0,
                    open: 0.45,
                });
                dir = (dir + V3::new(g.rng.signed(), 0.0, g.rng.signed()) * 0.25).normalize();
                p = p + dir * (length / steps as f32);
            }
            let sides = if spec.detail == Detail::Near { 10 } else { 6 };
            tube(g.mesh, &rr, sides, ROOT, seed, &[]);
        }
    }
    // Limbs, around the upper trunk, climbing into the dome.
    let limbs = match spec.detail {
        Detail::Far => 6,
        _ => 8 + (g.rng.f() * 3.0) as u32,
    };
    let mut az = g.rng.f() * core::f32::consts::TAU;
    for j in 0..limbs {
        let s = 0.34 + 0.6 * (j as f32 + g.rng.f() * 0.8) / limbs as f32;
        az += 2.399_963 + g.rng.signed() * 0.3;
        let out = V3::new(az.cos(), 0.0, az.sin());
        let elevation = (0.42 + 0.75 * (s - 0.34) + g.rng.signed() * 0.15).min(1.25);
        let dir = (out * elevation.cos() + V3::Y * elevation.sin()).normalize();
        let room = crown_radius * g.rng.range(0.75, 1.1) * (1.15 - 0.6 * (s - 0.34));
        let length = (room / elevation.cos().max(0.35)).min(h * 0.45);
        let r = trunk_r(s) * g.rng.range(0.5, 0.7);
        g.branch(1, trunk_at(s), dir, length, r, 0.12 * s * s + 0.05);
    }
    // The leader's top, splitting into the crown's crest.
    for _ in 0..3 {
        let az = g.rng.f() * core::f32::consts::TAU;
        let dir = (V3::Y * 2.2 + V3::new(az.cos(), 0.0, az.sin())).normalize();
        g.branch(2, trunk_at(0.96), dir, h * 0.12, trunk_r(0.96) * 0.8, 0.2);
    }
}

/// A sapling: a thin stem with tiers of level branches, each a fan of sprays.
pub fn sapling(base: V3, height: f32, seed: u64, mesh: &mut Mesh, sprays: &mut Vec<Item>) {
    let mut rng = Rng::new(seed);
    let r0 = 0.008 + 0.006 * height;
    let lean = V3::new(rng.signed() * 0.08, 1.0, rng.signed() * 0.08);
    let mut rings = Vec::new();
    let n = 8;
    for i in 0..=n {
        let s = i as f32 / n as f32;
        let at = base + V3::new(lean.x * s * height, s * height - 0.05, lean.z * s * height)
            + V3::new((s * 5.0 + seed as f32).sin() * 0.03, 0.0, 0.0);
        rings.push(Ring {
            at,
            radius: r0 * (1.0 - 0.75 * s),
            flex: 0.3 + 0.5 * s,
            open: 0.7,
        });
    }
    let byte = (seed & 0xff) as u8;
    tube(mesh, &rings, 6, STEM, byte, &[]);
    // Branches leave the stem by turns on two sides, in one plane, climbing a
    // little: a beech sapling is a flat fan held to the light.
    let branches = (3.0 + height * 2.6) as u32;
    let autumn = rng.range(0.1, 0.55);
    let plane = rng.f() * core::f32::consts::TAU;
    for k in 0..branches {
        let s = 0.22 + 0.74 * (k as f32 + 0.5) / branches as f32;
        let (at, _, _) = walk(&rings, s * height);
        let az = plane + if k % 2 == 0 { 0.0 } else { core::f32::consts::PI } + rng.signed() * 0.45;
        let elevation = rng.range(0.12, 0.5);
        let out = V3::new(az.cos() * elevation.cos(), elevation.sin(), az.sin() * elevation.cos());
        let len = (0.3 + 0.6 * (1.0 - s)) * height.min(2.4) * rng.range(0.7, 1.0);
        let segs = 4;
        let mut sub = Vec::new();
        let bend = V3::new(rng.signed(), 0.0, rng.signed()) * 0.08;
        for i in 0..=segs {
            let t = i as f32 / segs as f32;
            sub.push(Ring {
                at: at + out * (len * t) + bend * (t * t * len) - V3::Y * (0.1 * t * t * len),
                radius: r0 * 0.45 * (1.0 - 0.7 * t),
                flex: 0.6 + 0.4 * t,
                open: 0.75,
            });
        }
        tube(mesh, &sub, 4, STEM, byte, &[]);
        let count = (len / 0.09) as u32 + 2;
        let mut side = 1.0f32;
        for c in 0..count {
            let t = (c as f32 + 0.6) / count as f32;
            let (p, ahead, _) = walk(&sub, t * len);
            let flat = V3::new(ahead.x, ahead.y * 0.3, ahead.z).normalize();
            let across = flat.cross(V3::Y).normalize() * side;
            let turn = rng.range(0.5, 1.0);
            let axis = (flat * turn.cos() + across * turn.sin() - V3::Y * 0.06).normalize();
            let up = (V3::Y + V3::new(rng.signed(), 0.0, rng.signed()) * 0.2).normalize();
            let size = rng.range(0.26, 0.38);
            let turn_colour = (autumn + rng.signed() * 0.15 + 0.2 * s).max(0.0).min(1.0);
            let packed = info(0.7 + 0.3 * t, 0.8, 0, 0) & 0xffff
                | ((turn_colour * 255.0) as u32) << 16
                | 1 << 24;
            sprays.push(Item {
                at: [p.x, p.y, p.z],
                size,
                words: [oct(axis), oct(up), rng.next(), packed],
            });
            side = -side;
        }
    }
}

/// A fallen trunk lying along the ground, sunk a little into it, with its cut
/// ends closed.
pub fn log(start: V3, dir: V3, length: f32, radius: f32, seed: u64, mesh: &mut Mesh) {
    let mut rng = Rng::new(seed);
    let mut rings = Vec::new();
    let n = 18;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let p = start + dir * (length * t);
        let r = radius * (1.0 - 0.25 * t) * (1.0 + 0.04 * rng.signed());
        let y = path::ground(p.x, p.z) + r * 0.72;
        rings.push(Ring {
            at: V3::new(p.x, y, p.z),
            radius: r,
            flex: 0.0,
            open: 0.6,
        });
    }
    let byte = (seed & 0xff) as u8;
    tube(mesh, &rings, 22, LOG, byte, &[]);
    for (end, sign) in [(rings[0], -1.0f32), (rings[n], 1.0)] {
        let normal = dir * sign;
        let first = (mesh.vertices.len() / 28) as u32;
        let a = (if normal.y.abs() < 0.9 { V3::Y } else { V3::X }).cross(normal).normalize();
        let b = normal.cross(a);
        mesh.vertex(end.at, oct(normal), [0.0, -1.0], info(0.0, 0.6, LOG, byte));
        let sides = 22;
        for k in 0..=sides {
            let theta = k as f32 / sides as f32 * core::f32::consts::TAU;
            let p = end.at + (a * theta.cos() + b * theta.sin()) * (end.radius * 0.995);
            mesh.vertex(p, oct(normal), [k as f32 / sides as f32, -1.0 - end.radius], info(0.0, 0.6, LOG, byte));
        }
        for k in 0..sides {
            let (p, q) = (first + 1 + k, first + 2 + k);
            mesh.indices.extend_from_slice(&[first, p, q]);
        }
    }
}
