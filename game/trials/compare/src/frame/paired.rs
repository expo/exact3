//! Both executables drive this schedule. Diagnostic frames follow the same draw path.

/// The orbit is twice as distant so the grid's bounding sphere fits the vertical field.
pub const ORBIT_SCALE: f32 = 2.0;
const WARM: u64 = 100;
const LAST: u64 = WARM + 300;

#[derive(Default)]
pub struct Row {
    pub tick_cpu: u64,
    pub draw_cpu: u64,
    pub process_cpu: u64,
    pub elapsed_ns: u128,
    pub wait_ns: u128,
    pub retained: u64,
    pub visible: u64,
    pub triangles: u64,
    pub draws: u64,
    pub upload: u64,
    pub clip: [f32; 16],
}

pub struct Picture {
    pub rgba: Vec<u8>,
    pub reversed_depth: Option<Vec<u8>>,
}

pub trait Driver {
    type Rotation: PartialEq;
    fn rotations(&self) -> Vec<Self::Rotation>;
    fn tick(&self) -> u64;
    fn frame(&mut self, probe: bool) -> Result<Row, String>;
    fn picture(&mut self) -> Result<Picture, String>;
}

/// All eight corners enclose every rotated cube for the whole orbit. Their
/// screen coordinates also compare the two planar projections despite reversed depth.
fn camera(tick: u64, half: f32, m: &[f32; 16]) -> Result<(), String> {
    let mut line = format!("camera {tick}");
    use std::fmt::Write;
    for x in [-half, half] {
        for y in [-half, half] {
            for z in [-half, half] {
                let clip = |i: usize| m[i] * x + m[4 + i] * y + m[8 + i] * z + m[12 + i];
                let (u, v, depth, w) = (clip(0), clip(1), clip(2), clip(3));
                if !(w > 0. && u.abs() < w && v.abs() < w && (0.0..=w).contains(&depth)) {
                    return Err(format!("grid corner outside the frustum at tick {tick}"));
                }
                write!(line, " {} {}", u / w, v / w).unwrap();
            }
        }
    }
    println!("{line}");
    Ok(())
}

/// Runs one process. The probe counts exact RGBA differences from the clear corners.
pub fn run<D: Driver>(
    scene: &mut D,
    probe: bool,
    n: u32,
    width: usize,
    height: usize,
) -> Result<(), String> {
    let side = (1u32..)
        .find(|s| u64::from(*s).pow(3) >= u64::from(n))
        .unwrap();
    let half = (side - 1) as f32 + 3.0f32.sqrt() / 2.0;
    let mut before = Vec::new();
    for tick in 1..=LAST {
        let row = scene.frame(probe)?;
        if scene.tick() != tick {
            return Err(format!("expected one simulation tick per draw, at {tick}"));
        }
        if probe && tick == WARM - 1 {
            before = scene.rotations();
        }
        if probe && tick == WARM {
            let after = scene.rotations();
            if before.len() != n as usize || after.len() != before.len() {
                return Err("cube membership changed during warm-up".into());
            }
            let moved = before.iter().zip(after).filter(|(a, b)| **a != *b).count();
            let Picture {
                rgba,
                reversed_depth,
            } = scene.picture()?;
            if rgba.len() != width * height * 4 {
                return Err("read back the full RGBA8 target".into());
            }
            let clear = &rgba[..4];
            if clear[3] != 255 || (reversed_depth.is_none() && clear != [0, 0, 0, 255]) {
                return Err(format!("expected opaque background, read {clear:?}"));
            }
            println!(
                "background {} {} {} {}",
                clear[0], clear[1], clear[2], clear[3]
            );
            for i in [width - 1, width * (height - 1), width * height - 1] {
                if &rgba[4 * i..4 * i + 4] != clear {
                    return Err("keep the four clear corners outside the grid".into());
                }
            }
            let coloured = rgba.chunks_exact(4).filter(|p| *p != clear).count();
            if coloured == 0 {
                return Err("the final frame has no coloured cube pixels".into());
            }
            let covered = if let Some(depth) = reversed_depth {
                if depth.len() != rgba.len() {
                    return Err("read the full lit depth target".into());
                }
                let mut covered = 0;
                for (depth, pixel) in depth.chunks_exact(4).zip(rgba.chunks_exact(4)) {
                    let z = f32::from_le_bytes(depth.try_into().unwrap());
                    if !(0.0..=1.0).contains(&z) || (z == 0.0 && pixel != clear) {
                        return Err("lit depth and background disagree".into());
                    }
                    covered += usize::from(z > 0.0);
                }
                covered
            } else {
                coloured
            };
            println!("coloured {coloured}");
            println!("pixels {covered}");
            println!("moved {moved}");
        }
        if tick > WARM {
            if probe {
                camera(tick, half, &row.clip)?;
                println!(
                    "work {tick} {} {} {} {} {}",
                    row.retained, row.visible, row.triangles, row.draws, row.upload
                );
            } else {
                println!(
                    "sample {tick} {} {} {} {} {}",
                    row.tick_cpu, row.draw_cpu, row.process_cpu, row.elapsed_ns, row.wait_ns
                );
            }
        }
    }
    Ok(())
}

/// The two measured ticks with a full census of the submitted cube inputs.
pub fn snapshot(tick: u64) -> bool {
    matches!(tick, 101 | 400)
}

pub fn pose(tick: u64, slot: u32, p: [f32; 10]) {
    let [x, y, z, qx, qy, qz, qw, sx, sy, sz] = p;
    println!("pose {tick} {slot} {x} {y} {z} {qx} {qy} {qz} {qw} {sx} {sy} {sz}");
}

/// Indexed positions in draw order, before the instance transform.
pub fn triangle(tick: u64, vertices: [[f32; 3]; 3]) {
    let [[a, b, c], [d, e, f], [g, h, i]] = vertices;
    println!("triangle {tick} {a} {b} {c} {d} {e} {f} {g} {h} {i}");
}

pub fn word(bytes: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(bytes[i * 4..][..4].try_into().unwrap())
}
