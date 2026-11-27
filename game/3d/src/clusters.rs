//! Changed light bounds maintain cell membership; solid records are never read.
#[cfg(debug_assertions)]
use crate::ClusterWork;
use crate::Lamp;
use exact_game_core::math::{powf, sqrt, tan, Pose, Vec3};
use exact_game_core::{Camera, Lens};
use exact_game_render_core::{FrameAt, FrameData, ORTHOGRAPHIC_DEPTH};
pub(crate) const CELLS: usize = 16 * 9 * 24;
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Light {
    pub data: [f32; 16],
}
impl Light {
    pub fn new(l: Lamp, cone: [f32; 2], p: Pose) -> Self {
        let d = p.rotation.rotate(-Vec3::Z);
        let p = p.translation;
        Self {
            data: [
                p.x,
                p.y,
                p.z,
                l.range,
                l.colour[0],
                l.colour[1],
                l.colour[2],
                l.intensity,
                d.x,
                d.y,
                d.z,
                cone[0],
                cone[1],
                0.0,
                0.0,
                0.0,
            ],
        }
    }
    pub fn position(&self) -> Vec3 {
        Vec3::new(self.data[0], self.data[1], self.data[2])
    }
}
struct Projection {
    camera: Camera,
    span: [f32; 2],
    shift: [f32; 2],
    ends: [f32; 25],
    ortho: bool,
}
impl Projection {
    fn new(at: &FrameAt) -> Self {
        let aspect = at.pixels[0] as f32 / at.pixels[1] as f32;
        let (near, far, y, shift, ortho) = match at.camera.lens {
            Lens::Perspective {
                fov_y, near, shift, ..
            } => (
                near,
                1000.0f32.max(near * 2.0),
                tan(fov_y * 0.5),
                shift,
                false,
            ),
            Lens::Orthographic { height, shift, .. } => (
                -ORTHOGRAPHIC_DEPTH,
                ORTHOGRAPHIC_DEPTH,
                height * 0.5,
                shift,
                true,
            ),
            _ => unreachable!(),
        };
        let ends = std::array::from_fn(|i| {
            if ortho {
                near + (far - near) * i as f32 / 24.0
            } else {
                near * powf(far / near, i as f32 / 24.0)
            }
        });
        Self {
            camera: at.camera,
            span: [y * aspect, y],
            shift: [shift.x, shift.y],
            ends,
            ortho,
        }
    }
    fn in_view(&self, p: Vec3) -> Vec3 {
        self.camera
            .pose
            .rotation
            .inverse()
            .rotate(p - self.camera.pose.translation)
    }
    fn slice(&self, d: f32) -> usize {
        self.ends[1..24].partition_point(|e| *e <= d)
    }
    fn bounds(&self, l: &Light) -> [usize; 6] {
        let p = self.in_view(l.position());
        let r = l.data[3];
        let d = -p.z;
        if d + r < self.ends[0] {
            return [0; 6];
        }
        let mut b = [0, 16, 0, 9, self.slice(d - r), self.slice(d + r) + 1];
        if !self.ortho && d - r <= self.ends[0] {
            return b;
        }
        for a in 0..2 {
            let n = [16, 9][a] as f32;
            let c = [p.x, p.y][a];
            let sign = if a == 0 { 1.0 } else { -1.0 };
            let mut low = f32::MAX;
            let mut high = f32::MIN;
            for edge in [c - r, c + r] {
                for depth in [d - r, d + r] {
                    let scale = if self.ortho { 1.0 } else { depth };
                    let cell =
                        ((edge / (scale * self.span[a]) + self.shift[a]) * sign * 0.5 + 0.5) * n;
                    low = low.min(cell);
                    high = high.max(cell);
                }
            }
            if high < 0.0 || low > n {
                return [0; 6];
            }
            b[a * 2] = low.floor().max(0.0).min(n - 1.0) as usize;
            b[a * 2 + 1] = (high.floor() + 1.0).max(1.0).min(n) as usize;
        }
        b
    }
    fn score(&self, cell: usize, l: &Light, p: Vec3, direction: Vec3) -> f32 {
        let z = cell / 144;
        let far = if !self.ortho && z == 23 {
            f32::MAX
        } else {
            self.ends[z + 1]
        };
        let depth = (-p.z).max(self.ends[z]).min(far);
        let scale = if self.ortho { 1.0 } else { depth };
        let mut delta = Vec3::new(0.0, 0.0, -depth - p.z);
        for (a, i, n) in [(0, cell % 16, 16), (1, cell / 16 % 9, 9)] {
            let sign = if a == 0 { 1.0 } else { -1.0 };
            let edge = |i: usize| {
                ((i as f32 / n as f32 * 2.0 - 1.0) * sign - self.shift[a]) * self.span[a] * scale
            };
            let (lo, hi) = (edge(i), edge(i + 1));
            let c = [p.x, p.y][a];
            let d = c - c.max(lo.min(hi)).min(lo.max(hi));
            if a == 0 {
                delta.x = -d;
            } else {
                delta.y = -d;
            }
        }
        let d2 = delta.z * delta.z + delta.x * delta.x + delta.y * delta.y;
        let cone = if l.data[11] >= 0.0 && d2 > 0.0 {
            let t = ((direction.dot(delta / sqrt(d2)) - l.data[11]) / (l.data[12] - l.data[11]))
                .clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        } else {
            1.0
        };
        let window = (1.0 - (d2 / (l.data[3] * l.data[3])).powi(2)).max(0.0);
        l.data[4].max(l.data[5]).max(l.data[6]) * l.data[7] * window * window / d2.max(0.0001)
            * cone
    }
    fn header(&self, splits: [f32; 4]) -> [f32; 16] {
        let p = self.camera.pose.translation;
        let f = self.camera.pose.rotation.rotate(-Vec3::Z);
        [
            p.x,
            p.y,
            p.z,
            self.ends[0],
            f.x,
            f.y,
            f.z,
            0.0,
            self.ortho as u8 as f32,
            0.0,
            0.0,
            0.0,
            splits[0],
            splits[1],
            splits[2],
            splits[3],
        ]
    }
}
fn cells(b: [usize; 6]) -> impl Iterator<Item = usize> {
    (b[4]..b[5]).flat_map(move |z| {
        (b[2]..b[3]).flat_map(move |y| (b[0]..b[1]).map(move |x| (z * 9 + y) * 16 + x))
    })
}
fn bytes(data: &[f32]) -> Vec<u8> {
    data.iter().flat_map(|f| f.to_le_bytes()).collect()
}
pub(crate) struct Grid {
    camera: Option<(Camera, [u32; 2])>,
    lights: Vec<Light>,
    bounds: Vec<[usize; 6]>,
    cells: Vec<[u64; 4]>,
    touched: Vec<usize>,
    upload: Vec<u8>,
    dirty: Vec<bool>,
    header: [f32; 16],
    #[cfg(debug_assertions)]
    pub work: ClusterWork,
}
impl Grid {
    pub fn new() -> Self {
        Self {
            camera: None,
            lights: Vec::new(),
            bounds: Vec::new(),
            cells: vec![[0; 4]; CELLS],
            touched: Vec::with_capacity(CELLS),
            upload: Vec::with_capacity(CELLS * 16),
            dirty: vec![false; CELLS],
            header: [0.0; 16],
            #[cfg(debug_assertions)]
            work: ClusterWork::default(),
        }
    }
    pub fn update(
        &mut self,
        at: &FrameAt,
        lights: Vec<Light>,
        splits: [f32; 4],
        out: &mut FrameData<'_>,
        force: bool,
    ) {
        #[cfg(debug_assertions)]
        {
            self.work = ClusterWork::default();
        }
        let changed = self.camera != Some((at.camera, at.pixels));
        if !force && !changed && self.lights == lights && self.header[12..] == splits {
            return;
        }
        let projection = Projection::new(at);
        let header = projection.header(splits);
        if force || header != self.header {
            out.write(10, 0, &bytes(&header));
            #[cfg(debug_assertions)]
            {
                self.work.bytes += 64;
            }
            self.header = header;
        }
        if force || changed {
            out.write(10, 64, &bytes(&projection.ends[1..25]));
            #[cfg(debug_assertions)]
            {
                self.work.bytes += 96;
            }
        }
        let local: [(Vec3, Vec3); 256] = std::array::from_fn(|i| {
            lights.get(i).map_or((Vec3::ZERO, Vec3::ZERO), |l| {
                (
                    projection.in_view(l.position()),
                    projection
                        .camera
                        .pose
                        .rotation
                        .inverse()
                        .rotate(Vec3::new(l.data[8], l.data[9], l.data[10])),
                )
            })
        });
        self.touched.clear();
        for n in 0..self.lights.len().max(lights.len()) {
            if !force && !changed && self.lights.get(n) == lights.get(n) {
                continue;
            }
            let before = self.bounds.get(n).copied().unwrap_or([0; 6]);
            let after = lights.get(n).map_or([0; 6], |l| projection.bounds(l));
            for (bounds, add) in [(before, false), (after, true)] {
                for cell in cells(bounds) {
                    if !self.dirty[cell] {
                        self.dirty[cell] = true;
                        self.touched.push(cell);
                    }
                    if add {
                        self.cells[cell][n / 64] |= 1 << (n % 64);
                    } else {
                        self.cells[cell][n / 64] &= !(1 << (n % 64));
                    }
                    #[cfg(debug_assertions)]
                    {
                        self.work.visited += 1;
                    }
                }
            }
            if n == self.bounds.len() {
                self.bounds.push(after);
            } else {
                self.bounds[n] = after;
            }
            if let Some(l) = lights.get(n) {
                out.write(11, n as u64 * 64, &bytes(&l.data));
                #[cfg(debug_assertions)]
                {
                    self.work.bytes += 64;
                }
            }
        }
        self.bounds.truncate(lights.len());
        self.lights = lights;
        self.camera = Some((at.camera, at.pixels));
        // A rebuilt device needs zero cells too; otherwise only touched cells are written.
        if force {
            for (i, dirty) in self.dirty.iter_mut().enumerate() {
                if !*dirty {
                    *dirty = true;
                    self.touched.push(i);
                }
            }
        }
        #[cfg(debug_assertions)]
        {
            self.work.reached = self.touched.len() as u64;
        }
        #[cfg(debug_assertions)]
        let mut overflow = 0;
        self.touched.sort_unstable();
        let mut scores = [0.0; 256];
        self.upload.clear();
        let mut first = 0;
        for (number, &cell) in self.touched.iter().enumerate() {
            let mut indices = [0u8; 256];
            let mut len = 0;
            for (word, mut bits) in self.cells[cell].into_iter().enumerate() {
                while bits != 0 {
                    indices[len] = (word * 64 + bits.trailing_zeros() as usize) as u8;
                    bits &= bits - 1;
                    len += 1;
                }
            }
            #[cfg(debug_assertions)]
            {
                self.work.candidates += len as u64;
            }
            if len > 15 {
                for &i in &indices[..len] {
                    scores[i as usize] = projection.score(
                        cell,
                        &self.lights[i as usize],
                        local[i as usize].0,
                        local[i as usize].1,
                    );
                }
                indices[..len].select_nth_unstable_by(14, |a, b| {
                    scores[*b as usize]
                        .total_cmp(&scores[*a as usize])
                        .then(a.cmp(b))
                });
                indices[..15].sort_unstable_by(|a, b| {
                    scores[*b as usize]
                        .total_cmp(&scores[*a as usize])
                        .then(a.cmp(b))
                });
                #[cfg(debug_assertions)]
                {
                    overflow += 1;
                }
            }
            let mut data = [0u8; 16];
            let len = len.min(15);
            data[0] = len as u8;
            data[1..len + 1].copy_from_slice(&indices[..len]);
            if self.upload.is_empty() {
                first = cell;
            }
            self.upload.extend(data);
            self.dirty[cell] = false;
            if self.touched.get(number + 1) != Some(&(cell + 1)) {
                out.write(10, 160 + first as u64 * 16, &self.upload);
                self.upload.clear();
                #[cfg(debug_assertions)]
                {
                    self.work.writes += 1;
                }
            }
            #[cfg(debug_assertions)]
            {
                self.work.written += 1;
                self.work.bytes += 16;
            }
        }
        #[cfg(debug_assertions)]
        if overflow > 0 {
            eprintln!("local lights: {overflow} cells exceed fifteen; reduce overlapping ranges");
        }
    }
}

pub(crate) fn nearest(at: &FrameAt, lights: &mut Vec<Light>) {
    let projection = Projection::new(at);
    lights.retain(|l| projection.bounds(l) != [0; 6]);
    exact_game_core::data::shared_sort_by(lights, |a, b| {
        (a.position() - at.camera.pose.translation)
            .length_squared()
            .total_cmp(&(b.position() - at.camera.pose.translation).length_squared())
    });
}
