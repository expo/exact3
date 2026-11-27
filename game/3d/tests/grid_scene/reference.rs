//! A whole-grid definition: select lights, test every cell, then keep its best fifteen.
use super::{Source, State};
use exact_game_core::math::{cos, powf, tan, Vec3};
pub const HEADER: usize = 160;
pub const CELLS: usize = 16 * 9 * 24;
struct Light {
    words: [f32; 16],
    in_view: Vec3,
    direction: Vec3,
    bounds: [usize; 6],
}
fn words(l: &Source) -> [f32; 16] {
    let Source {
        pose,
        colour,
        intensity,
        range,
        cone,
        spot,
        enabled: _,
    } = *l;
    let d = pose.rotation.rotate(-Vec3::Z);
    [
        pose.translation.x,
        pose.translation.y,
        pose.translation.z,
        range,
        colour[0],
        colour[1],
        colour[2],
        intensity,
        d.x,
        d.y,
        d.z,
        if spot { cos(cone[1]).max(0.0) } else { -1.0 },
        if spot { cos(cone[0]) } else { -1.0 },
        0.0,
        0.0,
        0.0,
    ]
}
pub fn check(s: &State, grid: &[u8], lamps: &[u8]) -> Result<(), String> {
    if grid.len() != HEADER + CELLS * 16 {
        return Err(format!("grid layout: {}", grid.len()));
    }
    let p = s.eye.translation;
    let f = s.eye.rotation.rotate(-Vec3::Z);
    let wanted = [
        p.x,
        p.y,
        p.z,
        if s.ortho { -1000.0 } else { s.near },
        f.x,
        f.y,
        f.z,
        0.0,
        f32::from(s.ortho),
        0.0,
        0.0,
        0.0,
    ];
    for (i, want) in wanted.into_iter().enumerate() {
        let got = f32::from_le_bytes(grid[i * 4..i * 4 + 4].try_into().unwrap());
        if got != want {
            return Err(format!("camera word {i}: {got} != {want}"));
        }
    }
    let ends: [f32; 25] = std::array::from_fn(|i| {
        if s.ortho {
            -1000.0 + 2000.0 * i as f32 / 24.0
        } else {
            s.near * powf(1000.0f32.max(2.0 * s.near) / s.near, i as f32 / 24.0)
        }
    });
    for (i, end) in ends.iter().enumerate().take(24).skip(1) {
        let actual =
            f32::from_le_bytes(grid[64 + (i - 1) * 4..68 + (i - 1) * 4].try_into().unwrap());
        if actual != *end {
            return Err(format!("boundary {i}: {actual} != {end}"));
        }
    }
    let local = |p: Vec3| s.eye.rotation.inverse().rotate(p - s.eye.translation);
    let span = if s.ortho { s.height * 0.5 } else { tan(0.45) };
    let slice = |d: f32| ends[1..24].iter().filter(|&&e| e <= d).count();
    let mut expected: Vec<_> = s.lights[..s.count as usize]
        .iter()
        .filter(|l| l.enabled && l.range > 0.0)
        .map(|l| {
            let w = words(l);
            let p = local(l.pose.translation);
            let r = l.range;
            let depth = -p.z;
            let mut b = [0, 16, 0, 9, slice(depth - r), slice(depth + r) + 1];
            if depth + r < ends[0] {
                b = [0; 6];
            } else if s.ortho || depth - r > ends[0] {
                for axis in 0..2 {
                    let n = [16.0, 9.0][axis];
                    let centre = [p.x, p.y][axis];
                    let sign = if axis == 0 { 1.0 } else { -1.0 };
                    let mut values = Vec::new();
                    for edge in [centre - r, centre + r] {
                        for depth in [depth - r, depth + r] {
                            values.push(
                                (edge / (if s.ortho { span } else { depth * span }) * sign * 0.5
                                    + 0.5)
                                    * n,
                            );
                        }
                    }
                    let lo = values.iter().copied().fold(f32::INFINITY, f32::min);
                    let hi = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    if hi < 0.0 || lo > n {
                        b = [0; 6];
                        break;
                    }
                    b[axis * 2] = lo.floor().max(0.0).min(n - 1.0) as usize;
                    b[axis * 2 + 1] = (hi.floor() + 1.0).max(1.0).min(n) as usize;
                }
            }
            Light {
                words: w,
                in_view: p,
                direction: s
                    .eye
                    .rotation
                    .inverse()
                    .rotate(l.pose.rotation.rotate(-Vec3::Z)),
                bounds: b,
            }
        })
        .collect();
    if expected.len() > 256 {
        expected.retain(|l| l.bounds != [0; 6]);
        expected.sort_by(|a, b| {
            a.in_view
                .length_squared()
                .total_cmp(&b.in_view.length_squared())
        });
        expected.truncate(256);
    }
    // Device indices may follow retained owner order. Match the complete selected
    // multiset first, then use those actual indices in the independently built cells.
    let count = expected.len();
    let mut lights = Vec::new();
    for i in 0..count {
        let w: [f32; 16] = std::array::from_fn(|j| {
            f32::from_le_bytes(
                lamps[i * 64 + j * 4..i * 64 + j * 4 + 4]
                    .try_into()
                    .unwrap(),
            )
        });
        let Some(at) = expected.iter().position(|l| l.words == w) else {
            return Err(format!("selected light {i} differs"));
        };
        lights.push(expected.remove(at));
    }
    for cell in 0..CELLS {
        let (x, y, z) = (cell % 16, cell / 16 % 9, cell / 144);
        let mut occupants: Vec<_> = lights
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                let b = l.bounds;
                x >= b[0] && x < b[1] && y >= b[2] && y < b[3] && z >= b[4] && z < b[5]
            })
            .map(|(i, _)| i as u8)
            .collect();
        if occupants.len() > 15 {
            let score = |i: u8| {
                let l = &lights[i as usize];
                let p = l.in_view;
                let far = if !s.ortho && z == 23 {
                    f32::MAX
                } else {
                    ends[z + 1]
                };
                let depth = (-p.z).max(ends[z]).min(far);
                let scale = if s.ortho { 1.0 } else { depth };
                let mut delta = Vec3::new(0.0, 0.0, -depth - p.z);
                for (axis, index, n) in [(0, x, 16), (1, y, 9)] {
                    let sign = if axis == 0 { 1.0 } else { -1.0 };
                    let edge = |j: usize| (j as f32 / n as f32 * 2.0 - 1.0) * sign * span * scale;
                    let (a, b) = (edge(index), edge(index + 1));
                    let c = [p.x, p.y][axis];
                    let d = c.max(a.min(b)).min(a.max(b)) - c;
                    if axis == 0 {
                        delta.x = d;
                    } else {
                        delta.y = d;
                    }
                }
                let d2 = delta.z * delta.z + delta.x * delta.x + delta.y * delta.y;
                let window = (1.0 - (d2 / (l.words[3] * l.words[3])).powi(2)).max(0.0);
                let cone = if l.words[11] >= 0.0 && d2 > 0.0 {
                    let dot = l.direction.dot(delta / exact_game_core::math::sqrt(d2));
                    let t = ((dot - l.words[11]) / (l.words[12] - l.words[11])).clamp(0.0, 1.0);
                    t * t * (3.0 - 2.0 * t)
                } else {
                    1.0
                };
                l.words[4].max(l.words[5]).max(l.words[6]) * l.words[7] * window * window
                    / d2.max(0.0001)
                    * cone
            };
            occupants.sort_by(|a, b| score(*b).total_cmp(&score(*a)).then(a.cmp(b)));
            occupants.truncate(15);
        }
        let mut want = [0u8; 16];
        want[0] = occupants.len() as u8;
        want[1..occupants.len() + 1].copy_from_slice(&occupants);
        let got = &grid[HEADER + cell * 16..HEADER + (cell + 1) * 16];
        if got != want {
            return Err(format!("cell {cell}: {got:?} != {want:?}"));
        }
    }
    Ok(())
}
