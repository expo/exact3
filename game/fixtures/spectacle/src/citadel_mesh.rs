//! The fifth scene's citadel (LLP 1208.009), generated once at startup into a few
//! large shapes: a cathedral town on a cliff plateau, a bridge and gatehouse to a
//! lower spur, a ridge fortress, a pine forest, waterfalls into the chasm and a
//! ring of snowy peaks. Ambient occlusion is baked into vertex colours.

use exact_game_3d::{Shape, Vertex};
use exact_game_core::math::{atan2, sin_cos, sqrt, Vec3};
use std::f32::consts::{PI, TAU};

/// The main plateau's centre on the ground plane.
pub const MAIN: (f32, f32) = (0.0, -6.0);
/// The lower spur across the chasm, joined to the main plateau by the bridge.
pub const SPUR: (f32, f32) = (-26.0, -4.0);
/// The plateau rims, the bridge deck and the gate's floor.
pub const RIM_Y: f32 = 6.0;
/// The chasm floor and the valley.
pub const FLOOR_Y: f32 = -14.0;
/// The bridge runs along x at this z.
pub const BRIDGE_Z: f32 = -4.6;
/// The cathedral's west front faces the camera at this z, centred on this x.
pub const CATHEDRAL: (f32, f32) = (0.5, -5.0);
/// The burning quarter, east of the cathedral: `(x0, x1, z0, z1)`.
pub const EMBERS: (f32, f32, f32, f32) = (3.4, 9.0, -13.0, -3.0);

const MAIN_RISE: f32 = 2.4;
const SPUR_RISE: f32 = 1.0;

fn hash(x: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (z as u32).wrapping_mul(0xd816_3841)
        ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0x00ff_ffff) as f32 / 16_777_216.0
}

fn noise(x: f32, z: f32, seed: u32) -> f32 {
    let (ix, iz) = (x.floor(), z.floor());
    let (fx, fz) = (x - ix, z - iz);
    let (ux, uz) = (fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz));
    let (i, k) = (ix as i32, iz as i32);
    let a = hash(i, k, seed);
    let b = hash(i + 1, k, seed);
    let c = hash(i, k + 1, seed);
    let d = hash(i + 1, k + 1, seed);
    a + (b - a) * ux + (c - a) * uz + (a - b - c + d) * ux * uz
}

fn fbm(x: f32, z: f32, seed: u32, octaves: u32) -> f32 {
    let (mut sum, mut amp, mut f, mut norm) = (0.0, 0.5, 1.0, 0.0);
    for o in 0..octaves {
        sum += amp * noise(x * f, z * f, seed + o * 31);
        norm += amp;
        amp *= 0.5;
        f *= 2.03;
    }
    sum / norm
}

/// Ridged octaves: sharp crests where the noise crosses one half.
fn ridged(x: f32, z: f32, seed: u32, octaves: u32) -> f32 {
    let (mut sum, mut amp, mut f, mut norm) = (0.0, 0.5, 1.0, 0.0);
    for o in 0..octaves {
        let n = 1.0 - (noise(x * f, z * f, seed + o * 17) * 2.0 - 1.0).abs();
        sum += amp * n * n;
        norm += amp;
        amp *= 0.5;
        f *= 2.1;
    }
    sum / norm
}

/// Noise around a circle, so it closes on itself.
fn around(angle: f32, k: f32, seed: u32) -> f32 {
    let (s, c) = sin_cos(angle);
    noise(c * k + 7.0, s * k + 3.0, seed)
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).max(0.0).min(1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.max(0.0).min(1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn scale(c: [f32; 3], k: f32) -> [f32; 3] {
    [c[0] * k, c[1] * k, c[2] * k]
}

fn norm(v: Vec3) -> Vec3 {
    let l = sqrt(v.x * v.x + v.y * v.y + v.z * v.z);
    if l <= 1e-9 {
        Vec3::Y
    } else {
        v * (1.0 / l)
    }
}

/// Deterministic draws for placement.
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Rng {
        Rng(seed.wrapping_mul(0x9e37_79b9))
    }

    /// A counter through a full-avalanche mix, so successive draws do not
    /// fall on lines.
    pub fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9);
        let mut x = self.0;
        x = (x ^ (x >> 16)).wrapping_mul(0x21f0_aaad);
        x = (x ^ (x >> 15)).wrapping_mul(0x735a_2d97);
        x ^= x >> 15;
        (x >> 8) as f32 / 16_777_216.0
    }

    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}

pub fn main_radius(angle: f32) -> f32 {
    10.6 + 2.0 * (around(angle, 1.3, 11) - 0.5) + 0.8 * (around(angle, 3.5, 12) - 0.5)
}

pub fn spur_radius(angle: f32) -> f32 {
    6.4 + 1.2 * (around(angle, 1.4, 21) - 0.5) + 0.5 * (around(angle, 3.8, 22) - 0.5)
}

/// Fraction of the way from a plateau's centre to its rim, and that rim's radius.
fn plateau_at(x: f32, z: f32, centre: (f32, f32), radius: fn(f32) -> f32) -> (f32, f32) {
    let (dx, dz) = (x - centre.0, z - centre.1);
    let r = radius(atan2(dz, dx));
    (sqrt(dx * dx + dz * dz) / r, r)
}

/// The ground on either plateau, or the chasm floor off them.
pub fn plateau_top(x: f32, z: f32) -> f32 {
    let (f, _) = plateau_at(x, z, MAIN, main_radius);
    if f <= 1.0 {
        return RIM_Y + MAIN_RISE * (1.0 - f * f);
    }
    let (f, _) = plateau_at(x, z, SPUR, spur_radius);
    if f <= 1.0 {
        return RIM_Y + SPUR_RISE * (1.0 - f * f);
    }
    FLOOR_Y
}

/// The valley around the plateaus: the fortress ridge east, a wooded hill
/// south-west in front, and rolling ground rising toward the peaks.
pub fn terrain_y(x: f32, z: f32) -> f32 {
    let mut h = FLOOR_Y + 1.6 * fbm(x * 0.06, z * 0.06, 41, 3);
    let (rx, rz) = ((x - 22.0) / 7.5, (z + 5.0) / 24.0);
    let ridge = (1.0 - rx * rx).max(0.0) * (1.0 - rz * rz).max(0.0);
    h += 21.0 * ridge.powf(0.7) * (0.88 + 0.24 * fbm(x * 0.12, z * 0.12, 43, 3));
    let (hx, hz) = ((x + 30.0) / 13.0, (z - 15.0) / 11.0);
    let hill = (1.0 - hx * hx - hz * hz).max(0.0);
    h += 15.0 * hill.powf(0.8) * (0.85 + 0.3 * fbm(x * 0.15, z * 0.15, 47, 3));
    let (dx, dz) = (x - MAIN.0, z - MAIN.1);
    let far = sqrt(dx * dx + dz * dz);
    h += 10.0 * smooth(40.0, 110.0, far) * fbm(x * 0.03, z * 0.03, 49, 4);
    h
}

#[derive(Default)]
pub struct Mesh {
    v: Vec<Vertex>,
    i: Vec<u32>,
}

fn rgba(c: [f32; 3]) -> [u8; 4] {
    let q = |x: f32| (x.max(0.0).min(1.0) * 255.0) as u8;
    [q(c[0]), q(c[1]), q(c[2]), 255]
}

impl Mesh {
    pub fn shape(self) -> Shape {
        Shape {
            vertices: self.v,
            indices: self.i,
        }
    }

    fn push(&mut self, p: Vec3, n: Vec3, c: [f32; 3]) -> u32 {
        self.v.push(Vertex::new(p, n).colour(rgba(c)));
        (self.v.len() - 1) as u32
    }

    /// A flat polygon of three or four corners, wound to face `out`.
    fn face(&mut self, p: &[Vec3], c: &[[f32; 3]], out: Vec3) {
        let mut n = norm((p[1] - p[0]).cross(p[2] - p[0]));
        let flip = n.dot(out) < 0.0;
        if flip {
            n = n * -1.0;
        }
        let base = self.v.len() as u32;
        for (k, q) in p.iter().enumerate() {
            self.push(*q, n, c[k.min(c.len() - 1)]);
        }
        let tris: &[u32] = if p.len() == 4 {
            &[0, 1, 2, 0, 2, 3]
        } else {
            &[0, 1, 2]
        };
        for t in tris.chunks(3) {
            if flip {
                self.i.extend([base + t[0], base + t[2], base + t[1]]);
            } else {
                self.i.extend([base + t[0], base + t[1], base + t[2]]);
            }
        }
    }

    /// Four walls of a box, darkened toward their feet, and its top when asked.
    fn walls(&mut self, lo: Vec3, hi: Vec3, c: [f32; 3], top: bool) {
        let foot = scale(c, 0.58);
        let cols = [foot, foot, c, c];
        let (x0, y0, z0, x1, y1, z1) = (lo.x, lo.y, lo.z, hi.x, hi.y, hi.z);
        let v = Vec3::new;
        self.face(
            &[v(x1, y0, z0), v(x1, y0, z1), v(x1, y1, z1), v(x1, y1, z0)],
            &cols,
            Vec3::X,
        );
        self.face(
            &[v(x0, y0, z1), v(x0, y0, z0), v(x0, y1, z0), v(x0, y1, z1)],
            &cols,
            -Vec3::X,
        );
        self.face(
            &[v(x0, y0, z1), v(x1, y0, z1), v(x1, y1, z1), v(x0, y1, z1)],
            &cols,
            Vec3::Z,
        );
        self.face(
            &[v(x1, y0, z0), v(x0, y0, z0), v(x0, y1, z0), v(x1, y1, z0)],
            &cols,
            -Vec3::Z,
        );
        if top {
            self.face(
                &[v(x0, y1, z0), v(x1, y1, z0), v(x1, y1, z1), v(x0, y1, z1)],
                &[c],
                Vec3::Y,
            );
        }
    }

    /// A pitched roof over `lo..hi` (its eaves at `lo.y`), ridged along x or z,
    /// whose gable ends go into `gables` in the wall colour.
    #[allow(clippy::too_many_arguments)]
    fn gable(
        &mut self,
        gables: &mut Mesh,
        lo: Vec3,
        hi: Vec3,
        rise: f32,
        along_x: bool,
        roof: [f32; 3],
        wall: [f32; 3],
    ) {
        let o = 0.09;
        let y0 = lo.y;
        let y1 = lo.y + rise;
        let v = Vec3::new;
        let eave = scale(roof, 0.72);
        if along_x {
            let zm = (lo.z + hi.z) * 0.5;
            let (xa, xb) = (lo.x - o, hi.x + o);
            self.face(
                &[
                    v(xa, y0, hi.z + o),
                    v(xb, y0, hi.z + o),
                    v(xb, y1, zm),
                    v(xa, y1, zm),
                ],
                &[eave, eave, roof, roof],
                Vec3::new(0.0, 1.0, 1.0),
            );
            self.face(
                &[
                    v(xb, y0, lo.z - o),
                    v(xa, y0, lo.z - o),
                    v(xa, y1, zm),
                    v(xb, y1, zm),
                ],
                &[eave, eave, roof, roof],
                Vec3::new(0.0, 1.0, -1.0),
            );
            gables.face(
                &[v(lo.x, y0, lo.z), v(lo.x, y0, hi.z), v(lo.x, y1, zm)],
                &[wall],
                -Vec3::X,
            );
            gables.face(
                &[v(hi.x, y0, hi.z), v(hi.x, y0, lo.z), v(hi.x, y1, zm)],
                &[wall],
                Vec3::X,
            );
        } else {
            let xm = (lo.x + hi.x) * 0.5;
            let (za, zb) = (lo.z - o, hi.z + o);
            self.face(
                &[
                    v(hi.x + o, y0, zb),
                    v(hi.x + o, y0, za),
                    v(xm, y1, za),
                    v(xm, y1, zb),
                ],
                &[eave, eave, roof, roof],
                Vec3::new(1.0, 1.0, 0.0),
            );
            self.face(
                &[
                    v(lo.x - o, y0, za),
                    v(lo.x - o, y0, zb),
                    v(xm, y1, zb),
                    v(xm, y1, za),
                ],
                &[eave, eave, roof, roof],
                Vec3::new(-1.0, 1.0, 0.0),
            );
            gables.face(
                &[v(lo.x, y0, hi.z), v(hi.x, y0, hi.z), v(xm, y1, hi.z)],
                &[wall],
                Vec3::Z,
            );
            gables.face(
                &[v(hi.x, y0, lo.z), v(lo.x, y0, lo.z), v(xm, y1, lo.z)],
                &[wall],
                -Vec3::Z,
            );
        }
    }

    /// A spire or conical roof of `sides` faces.
    fn cone(&mut self, base: Vec3, r: f32, h: f32, sides: u32, c: [f32; 3], turn: f32) {
        let apex = base + Vec3::new(0.0, h, 0.0);
        let dark = scale(c, 0.7);
        for k in 0..sides {
            let (s0, c0) = sin_cos(turn + TAU * k as f32 / sides as f32);
            let (s1, c1) = sin_cos(turn + TAU * (k + 1) as f32 / sides as f32);
            let a = base + Vec3::new(c0 * r, 0.0, s0 * r);
            let b = base + Vec3::new(c1 * r, 0.0, s1 * r);
            let mid = Vec3::new((c0 + c1) * 0.5, 0.3, (s0 + s1) * 0.5);
            self.face(&[a, b, apex], &[dark, dark, c], mid);
        }
    }

    /// A round tower's wall, smooth-shaded, darkened toward its foot.
    fn drum(&mut self, base: Vec3, r: f32, h: f32, sides: u32, c: [f32; 3]) {
        let foot = scale(c, 0.6);
        let first = self.v.len() as u32;
        for k in 0..=sides {
            let (s, co) = sin_cos(TAU * k as f32 / sides as f32);
            let n = Vec3::new(co, 0.0, s);
            self.push(base + Vec3::new(co * r, 0.0, s * r), n, foot);
            self.push(base + Vec3::new(co * r, h, s * r), n, c);
        }
        for k in 0..sides {
            let a = first + k * 2;
            self.i.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
        }
    }

    /// A surface over a `rows` x `cols` lattice, smooth-shaded, its normals turned
    /// toward `out` at each point and coloured by `paint(point, normal)`.
    fn lattice(
        &mut self,
        rows: usize,
        cols: usize,
        wrap: bool,
        at: impl Fn(usize, usize) -> Vec3,
        out: impl Fn(Vec3) -> Vec3,
        paint: impl Fn(Vec3, Vec3) -> [f32; 3],
    ) {
        let p: Vec<Vec3> = (0..rows * cols).map(|k| at(k / cols, k % cols)).collect();
        let get = |r: usize, c: usize| p[r * cols + c];
        let first = self.v.len() as u32;
        for r in 0..rows {
            for c in 0..cols {
                let (cl, cr) = if wrap {
                    ((c + cols - 1) % cols, (c + 1) % cols)
                } else {
                    (c.saturating_sub(1), (c + 1).min(cols - 1))
                };
                let (ru, rd) = (r.saturating_sub(1), (r + 1).min(rows - 1));
                let du = get(r, cr) - get(r, cl);
                let dv = get(rd, c) - get(ru, c);
                let q = get(r, c);
                let mut n = norm(du.cross(dv));
                if n.dot(out(q)) < 0.0 {
                    n = n * -1.0;
                }
                self.push(q, n, paint(q, n));
            }
        }
        let last = if wrap { cols } else { cols - 1 };
        for r in 0..rows - 1 {
            for c in 0..last {
                let c1 = (c + 1) % cols;
                let a = first + (r * cols + c) as u32;
                let b = first + (r * cols + c1) as u32;
                let d = first + ((r + 1) * cols + c) as u32;
                let e = first + ((r + 1) * cols + c1) as u32;
                let face = (get(r, c1) - get(r, c)).cross(get(r + 1, c) - get(r, c));
                if face.dot(self.v[a as usize].normal) >= 0.0 {
                    self.i.extend([a, b, e, a, e, d]);
                } else {
                    self.i.extend([a, e, b, a, d, e]);
                }
            }
        }
    }
}

/// Everything the scene draws, one shape a material.
pub struct Citadel {
    pub stone: Mesh,
    pub roofs: Mesh,
    pub rock: Mesh,
    pub land: Mesh,
    pub peaks: Mesh,
    pub pines: Mesh,
    pub falls: Mesh,
    pub glow: Mesh,
}

const ROCK: [f32; 3] = [0.46, 0.41, 0.35];
const MOSS: [f32; 3] = [0.20, 0.27, 0.11];
const PAVING: [f32; 3] = [0.47, 0.43, 0.36];
const SLATE: [f32; 3] = [0.17, 0.20, 0.25];
const WINDOW: [f32; 3] = [0.07, 0.06, 0.06];

fn plateau(m: &mut Mesh, centre: (f32, f32), radius: fn(f32) -> f32, rise: f32, seed: u32) {
    const SIDES: usize = 120;
    let c = Vec3::new(centre.0, 0.0, centre.1);
    // The top: rings from the centre out to the rim.
    m.lattice(
        9,
        SIDES,
        true,
        |r, k| {
            let a = TAU * k as f32 / SIDES as f32;
            let f = r as f32 / 8.0;
            let (s, co) = sin_cos(a);
            let rr = radius(a) * f;
            c + Vec3::new(co * rr, RIM_Y + rise * (1.0 - f * f), s * rr)
        },
        |_| Vec3::Y,
        |q, _| {
            let g = fbm(q.x * 0.4, q.z * 0.4, seed, 3);
            mix(PAVING, MOSS, smooth(0.45, 0.7, g))
        },
    );
    // The cliff: from the rim to below the chasm floor, tapering and buckled.
    const ROWS: usize = 22;
    m.lattice(
        ROWS,
        SIDES,
        true,
        |r, k| {
            let a = TAU * k as f32 / SIDES as f32;
            let t = r as f32 / (ROWS - 1) as f32;
            let y = RIM_Y - t * (RIM_Y - FLOOR_Y + 1.5);
            let (s, co) = sin_cos(a);
            let crag = around(a, 6.0, seed + 3) - 0.5;
            let bulge = noise(a * 9.0, y * 0.35, seed + 5) - 0.5;
            let rr = if r == 0 {
                radius(a)
            } else {
                radius(a) * (1.0 - 0.07 * t) + 0.9 * crag + 0.8 * bulge * t.min(0.4) * 2.5
            };
            c + Vec3::new(co * rr, y, s * rr)
        },
        |q| Vec3::new(q.x - c.x, 0.0, q.z - c.z),
        |q, n| {
            let band = (q.y * 2.3 + 3.0 * noise(q.x * 0.3, q.z * 0.3, seed + 7)).sin() * 0.08;
            let depth = smooth(RIM_Y, FLOOR_Y, q.y);
            let a = atan2(q.z - c.z, q.x - c.x);
            let streak = noise(a * 40.0, q.y * 0.12, seed + 9);
            let base = [ROCK[0] + band, ROCK[1] + band * 0.9, ROCK[2] + band * 0.7];
            let lit = scale(base, (1.0 - 0.5 * depth) * (0.72 + 0.4 * streak));
            mix(lit, MOSS, smooth(0.35, 0.8, n.y) * 0.8)
        },
    );
}

fn window(m: &mut Mesh, centre: Vec3, along: Vec3, out: Vec3, w: f32, h: f32, c: [f32; 3]) {
    let p = centre + out * 0.015;
    let a = along * (w * 0.5);
    let u = Vec3::new(0.0, h * 0.5, 0.0);
    m.face(&[p - a - u, p + a - u, p + a + u, p - a + u], &[c], out);
}

struct House {
    lo: Vec3,
    hi: Vec3,
    wall: [f32; 3],
    roof: [f32; 3],
}

fn house(cit: &mut Citadel, h: &House, rng: &mut Rng, burning: bool) {
    cit.stone.walls(h.lo, h.hi, h.wall, false);
    let (w, d) = (h.hi.x - h.lo.x, h.hi.z - h.lo.z);
    let along_x = w >= d;
    let rise = 0.45 * w.min(d) + 0.15;
    let (stone, roofs) = (&mut cit.stone, &mut cit.roofs);
    roofs.gable(
        stone,
        Vec3::new(h.lo.x, h.hi.y, h.lo.z),
        h.hi,
        rise,
        along_x,
        h.roof,
        h.wall,
    );
    if rng.next() < 0.35 {
        let cx = h.lo.x + w * rng.range(0.25, 0.75);
        let cz = h.lo.z + d * rng.range(0.25, 0.75);
        cit.stone.walls(
            Vec3::new(cx - 0.09, h.hi.y, cz - 0.09),
            Vec3::new(cx + 0.09, h.hi.y + rise + 0.25, cz + 0.09),
            scale(h.wall, 0.8),
            true,
        );
    }
    // Windows, a row a storey, a few of them lit.
    let storeys = (((h.hi.y - h.lo.y) - 0.5) / 0.62).max(1.0) as u32;
    for s in 0..storeys {
        let y = h.lo.y + 0.75 + s as f32 * 0.62;
        if y > h.hi.y - 0.2 {
            break;
        }
        for (span, along, out, origin) in [
            (w, Vec3::X, Vec3::Z, Vec3::new(h.lo.x, y, h.hi.z)),
            (w, Vec3::X, -Vec3::Z, Vec3::new(h.lo.x, y, h.lo.z)),
            (d, Vec3::Z, Vec3::X, Vec3::new(h.hi.x, y, h.lo.z)),
            (d, Vec3::Z, -Vec3::X, Vec3::new(h.lo.x, y, h.lo.z)),
        ] {
            let n = ((span / 0.48) as u32).max(1);
            for k in 0..n {
                let at = origin + along * (span * (k as f32 + 0.5) / n as f32);
                let lit = rng.next() < if burning { 0.35 } else { 0.07 };
                let target = if lit { &mut cit.glow } else { &mut cit.stone };
                window(
                    target,
                    at,
                    along,
                    out,
                    0.13,
                    0.22,
                    if lit { [1.0, 0.8, 0.6] } else { WINDOW },
                );
            }
        }
    }
}

const PLASTERS: [[f32; 3]; 5] = [
    [0.80, 0.70, 0.54],
    [0.74, 0.58, 0.40],
    [0.62, 0.58, 0.52],
    [0.78, 0.64, 0.46],
    [0.68, 0.52, 0.38],
];

fn in_box(x: f32, z: f32, b: (f32, f32, f32, f32)) -> bool {
    x >= b.0 && x <= b.1 && z >= b.2 && z <= b.3
}

/// Houses packed over a plateau inside its wall, kept off the given lots.
fn town(
    cit: &mut Citadel,
    centre: (f32, f32),
    radius: fn(f32) -> f32,
    keep_off: &[(f32, f32, f32, f32)],
    seed: u32,
) {
    let mut rng = Rng::new(seed);
    let step = 1.72;
    let reach = 14.0;
    let n = (reach * 2.0 / step) as i32;
    for gx in 0..=n {
        for gz in 0..=n {
            let x = centre.0 - reach + gx as f32 * step + rng.range(-0.3, 0.3);
            let z = centre.1 - reach + gz as f32 * step + rng.range(-0.3, 0.3);
            let (f, _) = plateau_at(x, z, centre, radius);
            if f > 0.84 || keep_off.iter().any(|b| in_box(x, z, *b)) || rng.next() < 0.08 {
                continue;
            }
            let ground = plateau_top(x, z);
            let w = rng.range(0.95, 1.5);
            let d = rng.range(0.95, 1.45);
            let storeys = 1.0 + (rng.next() * 2.2 + (1.0 - f) * 1.2).floor();
            let height = 0.6 + 0.62 * storeys;
            let burning = in_box(x, z, EMBERS);
            let wall = PLASTERS[(rng.next() * PLASTERS.len() as f32) as usize % PLASTERS.len()];
            let tone = rng.range(0.85, 1.08);
            let roof = if burning {
                mix(scale(SLATE, 0.7), [0.10, 0.07, 0.05], rng.next())
            } else {
                scale(SLATE, rng.range(0.8, 1.25))
            };
            let lo = Vec3::new(x - w * 0.5, ground - 0.5, z - d * 0.5);
            let hi = Vec3::new(x + w * 0.5, ground + height, z + d * 0.5);
            if rng.next() < 0.06 {
                // A round tower among the houses.
                let r = 0.5;
                let top = ground + height + 1.6;
                cit.stone.drum(
                    Vec3::new(x, ground - 0.5, z),
                    r,
                    top - ground + 0.5,
                    12,
                    scale(wall, tone),
                );
                cit.roofs
                    .cone(Vec3::new(x, top, z), r + 0.12, 1.4, 12, roof, 0.0);
                continue;
            }
            let h = House {
                lo,
                hi,
                wall: scale(wall, tone),
                roof,
            };
            house(cit, &h, &mut rng, burning);
        }
    }
}

const CATH_STONE: [f32; 3] = [0.70, 0.60, 0.46];

fn cathedral(cit: &mut Citadel) {
    let (cx, front) = CATHEDRAL;
    let g = plateau_top(cx, front - 4.0) - 0.4;
    let v = Vec3::new;
    let st = CATH_STONE;
    let slate = scale(SLATE, 1.1);
    // Nave and its roof.
    let (nx0, nx1, nz0, nz1) = (cx - 1.4, cx + 1.4, front - 7.5, front);
    cit.stone
        .walls(v(nx0, g, nz0), v(nx1, g + 4.6, nz1), st, false);
    cit.roofs.gable(
        &mut cit.stone,
        v(nx0, g + 4.6, nz0),
        v(nx1, g + 4.6, nz1),
        2.0,
        false,
        slate,
        st,
    );
    // Aisles, lower, either side.
    for (x0, x1) in [(nx0 - 0.8, nx0), (nx1, nx1 + 0.8)] {
        cit.stone.walls(
            v(x0, g, nz0 + 0.3),
            v(x1, g + 2.6, nz1 - 0.2),
            scale(st, 0.95),
            false,
        );
        cit.roofs.gable(
            &mut cit.stone,
            v(x0, g + 2.6, nz0 + 0.3),
            v(x1, g + 2.6, nz1 - 0.2),
            0.5,
            false,
            slate,
            st,
        );
        // Buttresses with pinnacles, and tall lancets between them.
        let outer = if x0 < cx { x0 - 0.22 } else { x1 + 0.22 };
        let out = if x0 < cx { -Vec3::X } else { Vec3::X };
        let mut z = nz0 + 0.6;
        while z < nz1 - 0.4 {
            cit.stone.walls(
                v(outer - 0.11, g, z - 0.11),
                v(outer + 0.11, g + 3.3, z + 0.11),
                st,
                true,
            );
            cit.roofs
                .cone(v(outer, g + 3.3, z), 0.13, 0.6, 4, slate, PI * 0.25);
            let lancet_x = if x0 < cx { nx0 } else { nx1 };
            window(
                &mut cit.glow,
                v(lancet_x, g + 3.6, z + 0.45),
                Vec3::Z,
                out,
                0.22,
                0.75,
                [1.0, 0.8, 0.5],
            );
            z += 1.15;
        }
    }
    // Transept across the nave.
    let tz = front - 5.0;
    cit.stone.walls(
        v(cx - 3.0, g, tz - 0.9),
        v(cx + 3.0, g + 4.4, tz + 0.9),
        st,
        false,
    );
    cit.roofs.gable(
        &mut cit.stone,
        v(cx - 3.0, g + 4.4, tz - 0.9),
        v(cx + 3.0, g + 4.4, tz + 0.9),
        1.6,
        true,
        slate,
        st,
    );
    // Apse at the east end.
    cit.stone.drum(v(cx, g, nz0), 1.35, 4.2, 14, st);
    cit.roofs
        .cone(v(cx, g + 4.2, nz0), 1.45, 1.8, 14, slate, 0.0);
    // West towers with spires.
    for tx in [nx0 - 0.15, nx1 + 0.15] {
        let lo = v(tx - 0.6, g, front - 0.8);
        let hi = v(tx + 0.6, g + 8.0, front + 0.4);
        cit.stone.walls(lo, hi, st, true);
        for (ox, oz) in [(-0.6, -0.8), (0.6, -0.8), (-0.6, 0.4), (0.6, 0.4)] {
            cit.roofs.cone(
                v(tx + ox, g + 8.0, front - 0.2 + oz + 0.2),
                0.14,
                0.9,
                6,
                slate,
                0.0,
            );
        }
        cit.roofs
            .cone(v(tx, g + 8.0, front - 0.2), 0.62, 4.6, 8, slate, PI / 8.0);
        for y in [g + 5.2, g + 6.6] {
            window(
                &mut cit.stone,
                v(tx, y, front + 0.4),
                Vec3::X,
                Vec3::Z,
                0.26,
                0.9,
                WINDOW,
            );
        }
    }
    // The west front: a rose window over a deep portal.
    let face = front + 0.01;
    let rose = v(cx, g + 3.4, face);
    let ring = scale(st, 0.6);
    for k in 0..16 {
        let (s0, c0) = sin_cos(TAU * k as f32 / 16.0);
        let (s1, c1) = sin_cos(TAU * (k + 1) as f32 / 16.0);
        let (r0, r1) = (0.62, 0.75);
        cit.glow.face(
            &[
                rose,
                rose + v(c0 * r0, s0 * r0, 0.0),
                rose + v(c1 * r0, s1 * r0, 0.0),
            ],
            &[[1.0, 0.75, 0.55]],
            Vec3::Z,
        );
        cit.stone.face(
            &[
                rose + v(c0 * r0, s0 * r0, 0.0),
                rose + v(c0 * r1, s0 * r1, 0.0),
                rose + v(c1 * r1, s1 * r1, 0.0),
                rose + v(c1 * r0, s1 * r0, 0.0),
            ],
            &[ring],
            Vec3::Z,
        );
    }
    window(
        &mut cit.stone,
        v(cx, g + 1.3, face),
        Vec3::X,
        Vec3::Z,
        0.9,
        1.7,
        [0.05, 0.04, 0.04],
    );
    cit.roofs
        .cone(v(cx, g + 2.15, face + 0.05), 0.6, 0.9, 3, ring, PI * 0.5);
    // Crossing tower: a tall shaft, an open belfry and the great spire.
    let (bx, bz) = (cx, tz);
    let top = g + 11.0;
    cit.stone.walls(
        v(bx - 0.95, g + 4.0, bz - 0.95),
        v(bx + 0.95, top, bz + 0.95),
        st,
        true,
    );
    for (along, out, o) in [
        (Vec3::X, Vec3::Z, v(bx, 0.0, bz + 0.95)),
        (Vec3::X, -Vec3::Z, v(bx, 0.0, bz - 0.95)),
        (Vec3::Z, Vec3::X, v(bx + 0.95, 0.0, bz)),
        (Vec3::Z, -Vec3::X, v(bx - 0.95, 0.0, bz)),
    ] {
        for k in [-0.42, 0.42] {
            window(
                &mut cit.stone,
                o + along * k + v(0.0, top - 1.6, 0.0),
                along,
                out,
                0.3,
                1.5,
                WINDOW,
            );
        }
        window(
            &mut cit.stone,
            o + v(0.0, top - 4.2, 0.0),
            along,
            out,
            0.22,
            0.9,
            WINDOW,
        );
    }
    for (ox, oz) in [(-0.95, -0.95), (0.95, -0.95), (-0.95, 0.95), (0.95, 0.95)] {
        cit.roofs
            .cone(v(bx + ox, top, bz + oz), 0.2, 1.6, 6, slate, 0.0);
    }
    cit.roofs.cone(v(bx, top, bz), 1.0, 8.5, 8, slate, PI / 8.0);
}

/// Curtain walls round the main plateau's rim, towers along them and a gap
/// where the gatehouse stands.
fn curtain(cit: &mut Citadel, gate_angle: f32) {
    let wall = [0.60, 0.53, 0.44];
    let segments = 150;
    let mut tower_gap = 0;
    for k in 0..segments {
        let a0 = TAU * k as f32 / segments as f32;
        let a1 = TAU * (k + 1) as f32 / segments as f32;
        let mid = (a0 + a1) * 0.5;
        let off = ((mid - gate_angle + PI).rem_euclid(TAU) - PI).abs();
        if off < 0.16 {
            continue;
        }
        let at = |a: f32, inset: f32| {
            let (s, c) = sin_cos(a);
            let r = main_radius(a) - inset;
            Vec3::new(MAIN.0 + c * r, 0.0, MAIN.1 + s * r)
        };
        let (o0, o1, i0, i1) = (at(a0, 0.25), at(a1, 0.25), at(a0, 0.6), at(a1, 0.6));
        let (yb, yt) = (RIM_Y - 1.2, RIM_Y + 1.25);
        let up = |p: Vec3, y: f32| Vec3::new(p.x, y, p.z);
        let outward = Vec3::new(sin_cos(mid).1, 0.0, sin_cos(mid).0);
        let foot = scale(wall, 0.55);
        cit.stone.face(
            &[up(o0, yb), up(o1, yb), up(o1, yt), up(o0, yt)],
            &[foot, foot, wall, wall],
            outward,
        );
        cit.stone.face(
            &[up(i1, RIM_Y), up(i0, RIM_Y), up(i0, yt), up(i1, yt)],
            &[foot, foot, wall, wall],
            outward * -1.0,
        );
        cit.stone.face(
            &[up(o0, yt), up(o1, yt), up(i1, yt), up(i0, yt)],
            &[wall],
            Vec3::Y,
        );
        // A merlon on every other step.
        if k % 2 == 0 {
            let m0 = o0 + (o1 - o0) * 0.15;
            let m1 = o0 + (o1 - o0) * 0.85;
            let lo = Vec3::new(m0.x.min(m1.x) - 0.06, yt, m0.z.min(m1.z) - 0.06);
            let hi = Vec3::new(m0.x.max(m1.x) + 0.06, yt + 0.32, m0.z.max(m1.z) + 0.06);
            cit.stone.walls(lo, hi, wall, true);
        }
        tower_gap += 1;
        if tower_gap >= 11 {
            tower_gap = 0;
            let t = at(mid, 0.4);
            cit.stone.drum(
                Vec3::new(t.x, RIM_Y - 1.4, t.z),
                0.8,
                4.6,
                14,
                scale(wall, 1.05),
            );
            cit.roofs
                .cone(Vec3::new(t.x, RIM_Y + 3.2, t.z), 0.95, 2.1, 14, SLATE, 0.0);
        }
    }
}

/// How far from `centre` along x, at `z`, a plateau's rim lies on the side of `dir`.
fn rim_x(centre: (f32, f32), radius: fn(f32) -> f32, z: f32, dir: f32) -> f32 {
    let mut x = centre.0;
    while plateau_at(x, z, centre, radius).0 < 1.0 {
        x += dir * 0.05;
    }
    x
}

/// The gatehouse on the main rim and the bridge over the chasm to the spur.
/// Returns the gate's centre: the fly-through passes through its arch.
fn gate_and_bridge(cit: &mut Citadel) -> Vec3 {
    let v = Vec3::new;
    let z = BRIDGE_Z;
    let main_edge = rim_x(MAIN, main_radius, z, -1.0);
    let spur_edge = rim_x(SPUR, spur_radius, z, 1.0);
    let st = [0.64, 0.56, 0.45];
    let dark = scale(st, 0.45);
    // Gatehouse: two flanks, a block over a pointed arch, turrets at its corners.
    let gx = main_edge + 0.7;
    let (x0, x1) = (gx - 1.1, gx + 1.1);
    let (zw, zp) = (1.55, 0.62);
    let (floor, spring, apex, lintel, top) =
        (RIM_Y, RIM_Y + 1.9, RIM_Y + 2.75, RIM_Y + 2.95, RIM_Y + 4.8);
    cit.stone
        .walls(v(x0, floor - 1.5, z - zw), v(x1, top, z - zp), st, true);
    cit.stone
        .walls(v(x0, floor - 1.5, z + zp), v(x1, top, z + zw), st, true);
    cit.stone
        .walls(v(x0, lintel, z - zp), v(x1, top, z + zp), st, true);
    let arch = |u: f32| spring + (apex - spring) * (1.0 - u.abs().powf(1.6));
    let n = 10;
    for k in 0..n {
        let (u0, u1) = (
            -1.0 + 2.0 * k as f32 / n as f32,
            -1.0 + 2.0 * (k + 1) as f32 / n as f32,
        );
        let (za, zb) = (z + u0 * zp, z + u1 * zp);
        let (ya, yb) = (arch(u0), arch(u1));
        for (x, out) in [(x0, -Vec3::X), (x1, Vec3::X)] {
            cit.stone.face(
                &[
                    v(x, ya, za),
                    v(x, yb, zb),
                    v(x, lintel, zb),
                    v(x, lintel, za),
                ],
                &[st],
                out,
            );
        }
        cit.stone.face(
            &[v(x0, ya, za), v(x1, ya, za), v(x1, yb, zb), v(x0, yb, zb)],
            &[dark],
            -Vec3::Y,
        );
    }
    for (ox, oz) in [(x0, z - zw), (x1, z - zw), (x0, z + zw), (x1, z + zw)] {
        cit.stone.drum(v(ox, top - 1.2, oz), 0.32, 1.8, 10, st);
        cit.roofs
            .cone(v(ox, top + 0.6, oz), 0.4, 1.5, 10, SLATE, 0.0);
    }
    let mut k = 0.0;
    while k < 2.0 * zw {
        cit.stone.walls(
            v(x0 + 0.3, top, z - zw + k),
            v(x1 - 0.3, top + 0.35, z - zw + k + 0.22),
            st,
            true,
        );
        k += 0.45;
    }
    // Torches either side of the arch, outward.
    for oz in [-0.85, 0.85] {
        cit.glow.walls(
            v(x0 - 0.12, floor + 1.4, z + oz - 0.06),
            v(x0 - 0.02, floor + 1.62, z + oz + 0.06),
            [1.0, 0.7, 0.4],
            true,
        );
    }
    // The bridge: piers down to the chasm floor, pointed arches between them.
    let (bx0, bx1) = (spur_edge - 0.8, x0 + 0.05);
    let bw = 0.85;
    let piers = [bx0, (bx0 + bx1) * 0.5, bx1];
    let deck = RIM_Y;
    let bottom = |x: f32| -> f32 {
        for w in piers.windows(2) {
            let (a, b) = (w[0] + 0.5, w[1] - 0.5);
            if x > a && x < b {
                let u = (x - (a + b) * 0.5) / ((b - a) * 0.5);
                let half = (b - a) * 0.5;
                let spring = deck - 1.0 - half * 1.5;
                return spring + (deck - 0.9 - spring) * (1.0 - u.abs().powf(1.5));
            }
        }
        FLOOR_Y
    };
    let steps = ((bx1 - bx0) / 0.2) as usize;
    for s in 0..steps {
        let xa = bx0 + (bx1 - bx0) * s as f32 / steps as f32;
        let xb = bx0 + (bx1 - bx0) * (s + 1) as f32 / steps as f32;
        let (ya, yb) = (bottom(xa), bottom(xb));
        for (zz, out) in [(z + bw, Vec3::Z), (z - bw, -Vec3::Z)] {
            let shade_a = scale(st, 0.45 + 0.55 * smooth(FLOOR_Y, deck, ya));
            let shade_b = scale(st, 0.45 + 0.55 * smooth(FLOOR_Y, deck, yb));
            cit.stone.face(
                &[
                    v(xa, ya, zz),
                    v(xb, yb, zz),
                    v(xb, deck + 0.5, zz),
                    v(xa, deck + 0.5, zz),
                ],
                &[shade_a, shade_b, st, st],
                out,
            );
        }
        if ya > FLOOR_Y + 0.1 || yb > FLOOR_Y + 0.1 {
            cit.stone.face(
                &[
                    v(xa, ya, z - bw),
                    v(xb, yb, z - bw),
                    v(xb, yb, z + bw),
                    v(xa, ya, z + bw),
                ],
                &[dark],
                -Vec3::Y,
            );
        }
        cit.rock.face(
            &[
                v(xa, deck, z - bw + 0.15),
                v(xb, deck, z - bw + 0.15),
                v(xb, deck, z + bw - 0.15),
                v(xa, deck, z + bw - 0.15),
            ],
            &[PAVING],
            Vec3::Y,
        );
    }
    // Pier faces between the arches.
    for &p in &piers[1..2] {
        for (x, out) in [(p - 0.5, -Vec3::X), (p + 0.5, Vec3::X)] {
            let y = bottom(x + out.x * 0.01);
            cit.stone.face(
                &[
                    v(x, FLOOR_Y, z - bw),
                    v(x, FLOOR_Y, z + bw),
                    v(x, y, z + bw),
                    v(x, y, z - bw),
                ],
                &[dark, dark, st, st],
                out,
            );
        }
    }
    // Parapets, inner faces and tops.
    for zz in [z + bw - 0.15, z - bw + 0.15] {
        let out = if zz > z { -Vec3::Z } else { Vec3::Z };
        cit.stone.face(
            &[
                v(bx0, deck, zz),
                v(bx1, deck, zz),
                v(bx1, deck + 0.5, zz),
                v(bx0, deck + 0.5, zz),
            ],
            &[scale(st, 0.7), scale(st, 0.7), st, st],
            out,
        );
        let o = if zz > z { bw - 0.15 } else { -(bw - 0.15) };
        let edge = z + o + if zz > z { 0.15 } else { -0.15 };
        cit.stone.face(
            &[
                v(bx0, deck + 0.5, zz),
                v(bx1, deck + 0.5, zz),
                v(bx1, deck + 0.5, edge),
                v(bx0, deck + 0.5, edge),
            ],
            &[st],
            Vec3::Y,
        );
    }
    v(gx, floor, z)
}

/// The fortress along the east ridge's crest: a wall with towers.
fn ridge_fort(cit: &mut Citadel) {
    let wall = [0.58, 0.50, 0.40];
    let x = 21.5;
    let mut z = -20.0;
    while z < 10.0 {
        let (za, zb) = (z, z + 0.6);
        let ya = terrain_y(x, za);
        let yb = terrain_y(x, zb);
        let y = ya.max(yb);
        cit.stone.walls(
            Vec3::new(x - 0.35, ya.min(yb) - 1.5, za),
            Vec3::new(x + 0.35, y + 2.3, zb),
            wall,
            true,
        );
        if ((z + 20.0) / 0.6) as i32 % 2 == 0 {
            cit.stone.walls(
                Vec3::new(x - 0.38, y + 2.3, za + 0.1),
                Vec3::new(x + 0.38, y + 2.65, zb - 0.1),
                wall,
                true,
            );
        }
        z += 0.6;
    }
    for (k, tz) in [-19.0f32, -12.5, -6.0, 0.5, 7.0].iter().enumerate() {
        let g = terrain_y(x, *tz);
        if k % 2 == 0 {
            cit.stone.walls(
                Vec3::new(x - 1.1, g - 1.5, tz - 1.1),
                Vec3::new(x + 1.1, g + 6.0, tz + 1.1),
                wall,
                true,
            );
            cit.roofs
                .cone(Vec3::new(x, g + 6.0, *tz), 1.45, 4.8, 4, SLATE, PI * 0.25);
            for (ox, oz) in [(-1.1, -1.1), (1.1, -1.1), (-1.1, 1.1), (1.1, 1.1)] {
                cit.roofs.cone(
                    Vec3::new(x + ox, g + 6.0, tz + oz),
                    0.22,
                    1.3,
                    6,
                    SLATE,
                    0.0,
                );
            }
            for y in [g + 2.5, g + 4.3] {
                window(
                    &mut cit.stone,
                    Vec3::new(x - 1.1, y, *tz),
                    Vec3::Z,
                    -Vec3::X,
                    0.2,
                    0.45,
                    WINDOW,
                );
            }
        } else {
            cit.stone
                .drum(Vec3::new(x, g - 1.5, *tz), 1.0, 7.0, 14, wall);
            cit.roofs
                .cone(Vec3::new(x, g + 5.5, *tz), 1.2, 3.4, 14, SLATE, 0.0);
        }
    }
}

fn pine(m: &mut Mesh, base: Vec3, s: f32, c: [f32; 3]) {
    m.cone(
        base + Vec3::new(0.0, 0.2 * s, 0.0),
        0.62 * s,
        1.6 * s,
        7,
        c,
        base.x,
    );
    m.cone(
        base + Vec3::new(0.0, 1.05 * s, 0.0),
        0.44 * s,
        1.3 * s,
        7,
        scale(c, 1.12),
        base.z,
    );
}

fn forest(m: &mut Mesh, gate: Vec3) {
    let mut rng = Rng::new(97);
    let mut placed = 0;
    let mut tries = 0;
    while placed < 900 && tries < 20_000 {
        tries += 1;
        let x = rng.range(-70.0, 60.0);
        let z = rng.range(-50.0, 45.0);
        let y = terrain_y(x, z);
        if plateau_at(x, z, MAIN, main_radius).0 < 1.25
            || plateau_at(x, z, SPUR, spur_radius).0 < 1.3
        {
            continue;
        }
        if (z - gate.z).abs() < 2.0 && x > SPUR.0 && x < gate.x {
            continue;
        }
        // Denser on the hills, thinner on the valley floor.
        let lift = smooth(FLOOR_Y + 1.0, FLOOR_Y + 8.0, y);
        if rng.next() > 0.25 + 0.75 * lift {
            continue;
        }
        let autumn = rng.next() < 0.12;
        let c = if autumn {
            mix([0.50, 0.26, 0.07], [0.62, 0.42, 0.10], rng.next())
        } else {
            mix([0.06, 0.13, 0.06], [0.12, 0.19, 0.08], rng.next())
        };
        pine(m, Vec3::new(x, y - 0.2, z), rng.range(0.75, 1.35), c);
        placed += 1;
    }
    // A few on the plateau rims, outside the walls.
    for (centre, radius, n) in [
        (MAIN, main_radius as fn(f32) -> f32, 40),
        (SPUR, spur_radius as fn(f32) -> f32, 26),
    ] {
        for _ in 0..n {
            let a = rng.range(0.0, TAU);
            let (s, c) = sin_cos(a);
            let r = radius(a) * rng.range(0.9, 0.97);
            let (x, z) = (centre.0 + c * r, centre.1 + s * r);
            if centre == MAIN || (z - BRIDGE_Z).abs() < 1.5 {
                continue;
            }
            pine(
                m,
                Vec3::new(x, plateau_top(x, z) - 0.2, z),
                rng.range(0.6, 0.9),
                [0.08, 0.15, 0.07],
            );
        }
    }
}

fn valley(m: &mut Mesh) {
    const RINGS: usize = 48;
    const SIDES: usize = 160;
    let c = Vec3::new(MAIN.0, 0.0, MAIN.1);
    m.lattice(
        RINGS,
        SIDES,
        true,
        |r, k| {
            let t = r as f32 / (RINGS - 1) as f32;
            let rr = 0.5 + 170.0 * t * t;
            let (s, co) = sin_cos(TAU * k as f32 / SIDES as f32);
            let (x, z) = (c.x + co * rr, c.z + s * rr);
            Vec3::new(x, terrain_y(x, z), z)
        },
        |_| Vec3::Y,
        |q, n| {
            let grass = mix(
                [0.13, 0.18, 0.08],
                [0.22, 0.25, 0.11],
                fbm(q.x * 0.1, q.z * 0.1, 51, 3),
            );
            let rock = [0.33, 0.31, 0.28];
            mix(grass, rock, smooth(0.85, 0.6, n.y))
        },
    );
}

fn peaks(m: &mut Mesh) {
    const RINGS: usize = 26;
    const SIDES: usize = 300;
    let c = Vec3::new(MAIN.0, 0.0, MAIN.1);
    m.lattice(
        RINGS,
        SIDES,
        true,
        |r, k| {
            let t = r as f32 / (RINGS - 1) as f32;
            let rr = 190.0 + 320.0 * t;
            let a = TAU * k as f32 / SIDES as f32;
            let (s, co) = sin_cos(a);
            let (x, z) = (c.x + co * rr, c.z + s * rr);
            let envelope = (1.0 - ((rr - 330.0) / 140.0).powi(2)).max(0.0);
            let crest = ridged(x * 0.03, z * 0.03, 61, 5);
            let front = 0.55 + 0.45 * smooth(0.6, -0.2, s);
            Vec3::new(
                x,
                FLOOR_Y + envelope * front * (22.0 + 78.0 * crest * crest),
                z,
            )
        },
        |q| Vec3::new(c.x - q.x, 60.0, c.z - q.z),
        |q, n| {
            let rock = mix(
                [0.36, 0.38, 0.44],
                [0.48, 0.48, 0.52],
                noise(q.x * 0.08, q.z * 0.08, 63),
            );
            let line = 16.0 + 14.0 * noise(q.x * 0.03, q.z * 0.03, 65);
            let snow = smooth(line - 5.0, line + 5.0, q.y) * smooth(0.0, 0.4, n.y);
            let low = smooth(FLOOR_Y + 30.0, FLOOR_Y, q.y);
            mix(mix(rock, [0.90, 0.93, 0.97], snow), [0.14, 0.18, 0.10], low)
        },
    );
}

type Sheet = (f32, f32, f32, (f32, f32), fn(f32) -> f32);

/// Each fall: its angle on its plateau's rim, its width at the lip and at the
/// foot, the plateau's centre and its rim.
fn sheets() -> [Sheet; 4] {
    [
        (PI * 0.36, 0.85, 1.9, MAIN, main_radius),
        (PI * 0.47, 0.85, 1.9, MAIN, main_radius),
        (PI * 0.6, 0.85, 1.9, MAIN, main_radius),
        (PI * 0.5, 0.7, 1.5, SPUR, spur_radius),
    ]
}

/// Where a fall is, `drop` below its lip and `u` across it (`-0.5..=0.5`).
fn sheet_point(sheet: &Sheet, drop: f32, u: f32) -> Vec3 {
    let (a, w0, w1, centre, radius) = *sheet;
    let (s, co) = sin_cos(a);
    let out = Vec3::new(co, 0.0, s);
    let across = Vec3::new(-s, 0.0, co);
    let r = radius(a);
    let lip = Vec3::new(
        centre.0 + co * (r - 0.4),
        RIM_Y + 0.04,
        centre.1 + s * (r - 0.4),
    );
    let t = drop / (RIM_Y - FLOOR_Y);
    let width = w0 + (w1 - w0) * t;
    let fling = 0.5 + 1.05 * sqrt(drop) + 0.12 * (u * 9.0 + drop * 0.4).sin();
    lip + out * fling + across * (u * width) - Vec3::new(0.0, drop, 0.0)
}

/// Where each fall meets the chasm floor: the scene raises mist there.
pub fn fall_feet() -> [Vec3; 4] {
    sheets().map(|sheet| sheet_point(&sheet, RIM_Y - FLOOR_Y, 0.0))
}

/// Sheets of water pouring off the rims into the chasm.
fn falls(m: &mut Mesh) {
    for sheet in sheets() {
        let (a, ..) = sheet;
        let (s, co) = sin_cos(a);
        let out = Vec3::new(co, 0.2, s);
        const ROWS: usize = 30;
        m.lattice(
            ROWS,
            5,
            false,
            |row, k| {
                let t = row as f32 / (ROWS - 1) as f32;
                sheet_point(&sheet, t * t * (RIM_Y - FLOOR_Y), k as f32 / 4.0 - 0.5)
            },
            move |_| out,
            |_, _| [1.0, 1.0, 1.0],
        );
    }
}

/// Builds every shape of the citadel. Returns it and the gate's centre.
pub fn build() -> (Citadel, Vec3) {
    let mut cit = Citadel {
        stone: Mesh::default(),
        roofs: Mesh::default(),
        rock: Mesh::default(),
        land: Mesh::default(),
        peaks: Mesh::default(),
        pines: Mesh::default(),
        falls: Mesh::default(),
        glow: Mesh::default(),
    };
    plateau(&mut cit.rock, MAIN, main_radius, MAIN_RISE, 71);
    plateau(&mut cit.rock, SPUR, spur_radius, SPUR_RISE, 73);
    let gate = gate_and_bridge(&mut cit);
    let gate_angle = atan2(gate.z - MAIN.1, gate.x - MAIN.0);
    curtain(&mut cit, gate_angle);
    cathedral(&mut cit);
    let (cx, front) = CATHEDRAL;
    let cathedral_lot = (cx - 3.4, cx + 3.4, front - 9.4, front + 1.4);
    let street = (gate.x - 1.0, cx - 1.0, BRIDGE_Z - 1.9, BRIDGE_Z + 1.9);
    let square = (cx - 2.6, cx + 2.6, front + 1.0, front + 3.0);
    town(
        &mut cit,
        MAIN,
        main_radius,
        &[cathedral_lot, street, square],
        83,
    );
    town(
        &mut cit,
        SPUR,
        spur_radius,
        &[(SPUR.0 + 1.5, SPUR.0 + 8.0, BRIDGE_Z - 1.6, BRIDGE_Z + 1.6)],
        89,
    );
    // A chapel tower on the spur.
    let (sx, sz) = (SPUR.0 - 1.0, SPUR.1 - 2.0);
    let g = plateau_top(sx, sz) - 0.4;
    cit.stone.walls(
        Vec3::new(sx - 0.7, g, sz - 0.7),
        Vec3::new(sx + 0.7, g + 6.2, sz + 0.7),
        CATH_STONE,
        true,
    );
    cit.roofs
        .cone(Vec3::new(sx, g + 6.2, sz), 0.8, 4.0, 8, SLATE, PI / 8.0);
    ridge_fort(&mut cit);
    forest(&mut cit.pines, gate);
    valley(&mut cit.land);
    peaks(&mut cit.peaks);
    falls(&mut cit.falls);
    (cit, gate)
}

/// The gate's centre, without building anything: the fly-through aims at it.
pub fn gate_centre() -> Vec3 {
    let main_edge = rim_x(MAIN, main_radius, BRIDGE_Z, -1.0);
    Vec3::new(main_edge + 0.7, RIM_Y, BRIDGE_Z)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shape_is_whole_with_finite_points_and_unit_normals() {
        let (cit, gate) = build();
        assert_eq!(gate, gate_centre());
        for (name, m) in [
            ("stone", &cit.stone),
            ("roofs", &cit.roofs),
            ("rock", &cit.rock),
            ("land", &cit.land),
            ("peaks", &cit.peaks),
            ("pines", &cit.pines),
            ("falls", &cit.falls),
            ("glow", &cit.glow),
        ] {
            assert!(
                !m.i.is_empty() && m.i.len() % 3 == 0,
                "{name} is empty or torn"
            );
            assert!(
                m.i.iter().all(|&k| (k as usize) < m.v.len()),
                "{name} indexes past its vertices"
            );
            assert!(
                m.v.iter().all(|v| v.position.x.is_finite()
                    && v.position.y.is_finite()
                    && v.position.z.is_finite()),
                "{name} has a point that is not finite"
            );
            assert!(
                m.v.iter().all(|v| (v.normal.length() - 1.0).abs() < 1e-3),
                "{name} has a normal not of unit length"
            );
        }
    }
}
