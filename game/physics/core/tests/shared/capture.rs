// Test-only observer. Shape descriptions come from the authoring fixture.
// Each record contains the actual rigid poses before and after every event.
use exact_game_math::{Pose, Vec3};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::PathBuf,
};
pub struct Part(pub u8, pub [f64; 3], pub Pose);
pub struct Solid(pub u32, pub Pose, pub Vec<Part>);
pub struct Capture {
    pub ids: Vec<u32>,
    output: BufWriter<File>,
    samples: usize,
}
pub fn seven(p: Pose) -> [f32; 7] {
    let t = p.translation;
    let q = p.rotation;
    [t.x, t.y, t.z, q.w, q.x, q.y, q.z]
}
pub fn selected(i: usize) -> bool {
    std::env::var("SWEEP_CASES").map_or(false, |s| {
        s.split(',').any(|a| a.parse::<usize>().ok() == Some(i))
    })
}
impl Capture {
    pub fn open(i: usize, div: usize, solids: Vec<Solid>, tris: Vec<[Vec3; 3]>) -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("SWEEP_RECORD")?);
        if !selected(i) {
            return None;
        }
        let stem = format!("{i}-{div}");
        let mut meta = BufWriter::new(File::create(dir.join(format!("{stem}.geo"))).unwrap());
        for Solid(id, pose, parts) in &solids {
            write!(meta, "S {id}").unwrap();
            for x in seven(*pose) {
                write!(meta, " {x:e}").unwrap();
            }
            writeln!(meta).unwrap();
            for Part(k, h, l) in parts {
                write!(meta, "G {k}").unwrap();
                for v in h {
                    write!(meta, " {v:e}").unwrap();
                }
                for x in seven(*l) {
                    write!(meta, " {x:e}").unwrap();
                }
                writeln!(meta).unwrap();
                if *k == 4 {
                    for i in 0..24 {
                        let angle = i as f32 * (std::f32::consts::TAU / 24.);
                        let (s, c) = exact_game_math::sin_cos(angle);
                        writeln!(meta, "R {:e} {:e}", h[0] as f32 * c, h[0] as f32 * s).unwrap();
                    }
                }
            }
        }
        for t in tris {
            write!(meta, "T").unwrap();
            for v in t {
                write!(meta, " {:e} {:e} {:e}", v.x, v.y, v.z).unwrap();
            }
            writeln!(meta).unwrap();
        }
        // Round-trip the source f32 numbers in the independent reader.
        Some(Self {
            ids: solids.iter().map(|s| s.0).collect(),
            output: BufWriter::new(File::create(dir.join(format!("{stem}.bin"))).unwrap()),
            samples: 256,
        })
    }
    fn u(&mut self, x: u32) {
        self.output.write_all(&x.to_le_bytes()).unwrap()
    }
    fn float(&mut self, x: f32) {
        self.u(x.to_bits())
    }
    pub fn flight(
        &mut self,
        sub: u64,
        from: f32,
        to: f32,
        mut read: impl FnMut(u32, f32) -> Option<(Pose, bool)>,
    ) {
        self.u(4);
        self.u(sub as u32);
        self.float(from);
        self.float(to);
        let n = if to > from { self.samples } else { 0 };
        self.u(n as u32);
        for i in 0..self.ids.len() {
            let id = self.ids[i];
            // A sleeping or static root may be absent from the step's working set.
            let Some(first) = read(id, from) else {
                self.u(0);
                continue;
            };
            let mut pp = Vec::with_capacity(n + 1);
            pp.push((0, seven(first.0), first.1));
            for k in 1..=n {
                let t = if k == n {
                    to
                } else {
                    from + (to - from) * (k as f32 / n as f32)
                };
                let (v, held) = read(id, t).unwrap();
                let v = seven(v);
                let last = pp.last().unwrap();
                if last.1 != v || last.2 != held {
                    pp.push((k, v, held));
                }
            }
            self.u(pp.len() as u32);
            for (k, p, held) in pp {
                self.u(k as u32);
                self.u(u32::from(held));
                for x in p {
                    self.float(x);
                }
            }
        }
    }
    pub fn retry(&mut self) {
        self.u(3)
    }
    /// A prescribed pair the advance budget ended before certifying: the
    /// step accepts its paths uncertified (LLP 1188 D4).
    pub fn uncertified(&mut self, ids: [u32; 2]) {
        if ids.into_iter().all(|id| self.ids.contains(&id)) {
            self.u(7);
            self.u(ids[0].min(ids[1]));
            self.u(ids[0].max(ids[1]));
        }
    }
    pub fn attachment(&mut self, root: u32, owner: u32, at: f32) {
        self.u(6);
        self.u(root);
        self.u(owner);
        self.float(at);
    }
    pub fn adjacent(&mut self, sub: u64, ids: [u32; 2], t: f32, poses: [[Pose; 2]; 2]) {
        if !ids.into_iter().all(|id| self.ids.contains(&id)) {
            return;
        }
        self.u(5);
        self.u(sub as u32);
        for id in ids {
            self.u(id);
        }
        self.float(t);
        self.float(t.next_up());
        for pair in poses {
            for p in pair {
                for v in seven(p) {
                    self.float(v);
                }
            }
        }
    }
    pub fn end(&mut self, poses: &[Pose]) {
        self.u(2);
        for &p in poses {
            for x in seven(p) {
                self.float(x)
            }
        }
    }
}
